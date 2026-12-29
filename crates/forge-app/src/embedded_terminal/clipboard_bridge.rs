//! User-authorized clipboard reads for embedded PTYs. Never checkpoint
//! clipboard data, read on child request, or forward arbitrary host escapes.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    collections::VecDeque,
    io::{self, Read},
    path::Path,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_REQUESTS: usize = 8;
const TTL: Duration = Duration::from_secs(8);

// Query MIME types before reading. A clipboard provider may allow only one
// data read. Bound both the wait for the owner and the bytes buffered by Forge.
#[cfg(target_os = "linux")]
fn wl_paste(args: &[&str], limit: usize) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("timeout")
        .args(["-s", "KILL", "0.5", "wl-paste"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes);
    let status = child.wait().ok()?;
    (status.success() && read.is_ok() && bytes.len() <= limit).then_some(bytes)
}

#[cfg(target_os = "linux")]
fn linux_image(read: impl Fn(&[&str], usize) -> Option<Vec<u8>>) -> Option<Payload> {
    let types = read(&["--list-types"], 4096)?;
    let types = std::str::from_utf8(&types).ok()?;
    let mime = ["image/png", "image/jpeg"]
        .into_iter()
        .find(|mime| types.lines().any(|line| line == *mime))?;
    let data = read(&["--no-newline", "--type", mime], MAX_BYTES)?;
    Payload::from_image(mime, data).ok()
}

#[derive(Default)]
pub(crate) struct Payload {
    text: Option<Vec<u8>>,
    image: Option<(&'static str, Vec<u8>)>,
}
impl Payload {
    fn available(&self) -> bool {
        self.text.is_some() || self.image.is_some()
    }

    // Only called by a user paste gesture, not by a child OSC request.
    pub(crate) fn native(_prefer_image: bool) -> Self {
        #[cfg(target_os = "linux")]
        if _prefer_image {
            if let Some(image) = linux_image(wl_paste) {
                return image;
            }
        }
        let Ok(mut clipboard) = crate::host_clipboard::try_open_native().ok_or(()) else {
            return Self::default();
        };
        let text = clipboard
            .get_text()
            .ok()
            .filter(|s| s.len() <= MAX_BYTES)
            .map(String::into_bytes);
        let image = clipboard.get_image().ok().and_then(|image| {
            use image::{codecs::png::PngEncoder, ImageEncoder};
            let width = u32::try_from(image.width).ok()?;
            let height = u32::try_from(image.height).ok()?;
            // Bound uncompressed pixel count as well as encoded data.
            if width == 0
                || height == 0
                || image.width.checked_mul(image.height)?.checked_mul(4)? > 32 * 1024 * 1024
            {
                return None;
            }
            let mut out = Vec::new();
            PngEncoder::new(&mut out)
                .write_image(&image.bytes, width, height, image::ExtendedColorType::Rgba8)
                .ok()?;
            (out.len() <= MAX_BYTES).then_some(("image/png", out))
        });
        Self { text, image }
    }

    pub(crate) fn image_bytes(&self) -> Option<(&'static str, &[u8])> {
        self.image.as_ref().map(|(mime, b)| (*mime, b.as_slice()))
    }
    pub(crate) fn text(&self) -> Option<&[u8]> {
        self.text.as_deref()
    }
    pub(crate) fn from_image(mime: &'static str, data: Vec<u8>) -> io::Result<Self> {
        if data.len() > MAX_BYTES
            || !match mime {
                "image/png" => data.starts_with(b"\x89PNG\r\n\x1a\n"),
                "image/jpeg" => data.starts_with(b"\xff\xd8\xff"),
                _ => false,
            }
        {
            return Err(io::Error::other("Invalid clipboard image"));
        }
        Ok(Self {
            text: None,
            image: Some((mime, data)),
        })
    }

    pub(super) fn file(path: &Path) -> io::Result<Self> {
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
            return Err(io::Error::other(
                "Choose a regular PNG or JPEG file up to 4 MiB",
            ));
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut data)?;
        let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if data.starts_with(b"\xff\xd8\xff") {
            "image/jpeg"
        } else {
            return Err(io::Error::other("Choose a PNG or JPEG image"));
        };
        if data.len() > MAX_BYTES {
            return Err(io::Error::other("Image exceeds 4 MiB"));
        }
        Ok(Self {
            text: None,
            image: Some((mime, data)),
        })
    }
}

#[derive(Debug)]
enum Request {
    Text,
    Kitty {
        id: String,
        types: Vec<String>,
        primary: bool,
    },
}
#[derive(Default)]
pub(super) struct Bridge {
    grant: Option<(Instant, Payload)>,
    pending: VecDeque<Request>,
}
// Parser copies (e.g. selections) are not clipboard owners.
impl Clone for Bridge {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl Bridge {
    pub(super) fn grant(&mut self, data: Payload) {
        self.grant = data.available().then(|| (Instant::now(), data));
        // A request received before the gesture cannot consume this grant.
        self.pending.clear();
    }
    pub(super) fn revoke(&mut self) {
        self.grant = None;
    }
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty()
    }
    fn enqueue(&mut self, req: Request) {
        if self.pending.len() < MAX_REQUESTS {
            self.pending.push_back(req);
        }
    }
    pub(super) fn osc52(&mut self, selector: &[u8]) {
        if selector.is_empty() || selector == b"c" {
            self.enqueue(Request::Text);
        }
    }
    /// Read-side subset of OSC 5522. Only explicit clipboard reads are
    /// accepted; no password grants, primary selection, or rich writes.
    pub(super) fn osc(&mut self, params: &[&[u8]]) -> bool {
        if params.first() != Some(&b"5522".as_slice()) {
            return false;
        }
        let [_, meta, payload] = params else {
            return true;
        };
        if meta.len() > 1024 || payload.len() > 2048 {
            return true;
        }
        let Ok(meta) = std::str::from_utf8(meta) else {
            return true;
        };
        let mut id = String::new();
        let mut read = false;
        let mut primary = false;
        for pair in meta.split(':') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match key {
                "type" => read = value == "read",
                "id" => {
                    id = value
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || "-_+.".contains(*c))
                        .take(80)
                        .collect()
                }
                "loc" => primary = value != "clipboard",
                _ => {}
            }
        }
        if !read {
            return true;
        }
        let Ok(decoded) = STANDARD.decode(payload) else {
            return true;
        };
        let Ok(types) = String::from_utf8(decoded) else {
            return true;
        };
        let types = types
            .split_ascii_whitespace()
            .take(16)
            .map(str::to_owned)
            .collect();
        self.enqueue(Request::Kitty { id, types, primary });
        true
    }
    /// Called by the attached frontend only; data never enters the runtime
    /// checkpoint or the output log. A list query does not consume the grant.
    pub(super) fn take_replies(&mut self, focused: bool) -> Vec<Vec<u8>> {
        if !focused || self.grant.as_ref().is_some_and(|(t, _)| t.elapsed() > TTL) {
            self.revoke();
        }
        let mut replies = Vec::new();
        while let Some(req) = self.pending.pop_front() {
            match req {
                Request::Text => {
                    let data = self.grant.take().and_then(|(_, p)| p.text);
                    let mut out = b"\x1b]52;c;".to_vec();
                    if let Some(data) = data {
                        out.extend(STANDARD.encode(data).as_bytes());
                    }
                    out.extend(b"\x1b\\");
                    replies.push(out);
                }
                Request::Kitty { id, types, primary } => {
                    let mut out = Vec::new();
                    if primary {
                        packet(&mut out, &id, "ENOSYS", None);
                    } else if let Some((_, data)) = self.grant.as_ref() {
                        packet(&mut out, &id, "OK", None);
                        if types == ["."] {
                            let mut available = Vec::new();
                            if data.text.is_some() {
                                available.push("text/plain");
                            }
                            if let Some((mime, _)) = &data.image {
                                available.push(*mime);
                            }
                            packet(
                                &mut out,
                                &id,
                                "DATA",
                                Some((".", available.join(" ").as_bytes())),
                            );
                        } else {
                            let mut sent = false;
                            // One payload per authorization; prioritize image
                            // if requested, so a large reply is bounded.
                            if let Some((mime, bytes)) = &data.image {
                                if types.iter().any(|t| t == mime) {
                                    for chunk in bytes.chunks(4096) {
                                        packet(&mut out, &id, "DATA", Some((mime, chunk)));
                                    }
                                    sent = true;
                                }
                            }
                            if !sent && types.iter().any(|t| t == "text/plain") {
                                if let Some(bytes) = &data.text {
                                    for chunk in bytes.chunks(4096) {
                                        packet(&mut out, &id, "DATA", Some(("text/plain", chunk)));
                                    }
                                }
                            }
                            self.revoke();
                        }
                        packet(&mut out, &id, "DONE", None);
                    } else {
                        packet(&mut out, &id, "EPERM", None);
                    }
                    replies.push(out);
                }
            }
        }
        replies
    }
}
fn packet(out: &mut Vec<u8>, id: &str, status: &str, data: Option<(&str, &[u8])>) {
    use std::io::Write;
    let _ = write!(out, "\x1b]5522;type=read:status={status}");
    if !id.is_empty() {
        let _ = write!(out, ":id={id}");
    }
    if let Some((mime, bytes)) = data {
        let _ = write!(
            out,
            ":mime={};{}",
            STANDARD.encode(mime),
            STANDARD.encode(bytes)
        );
    }
    out.extend(b"\x1b\\");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn image_offer_reads_only_one_supported_type_and_validates_bytes() {
        for (types, mime, bytes) in [
            (
                "image/jpeg\nimage/png\n",
                "image/png",
                &b"\x89PNG\r\n\x1a\nabc"[..],
            ),
            ("image/jpeg\n", "image/jpeg", &b"\xff\xd8\xffabc"[..]),
        ] {
            let payload = linux_image(|args, limit| {
                if args == ["--list-types"] {
                    return Some(types.as_bytes().to_vec());
                }
                assert_eq!(args, ["--no-newline", "--type", mime]);
                assert_eq!(limit, MAX_BYTES);
                Some(bytes.to_vec())
            })
            .unwrap();
            assert_eq!(payload.image_bytes(), Some((mime, bytes)));
        }
        assert!(linux_image(|args, _| {
            assert_eq!(args, ["--list-types"]);
            Some(b"text/plain\n".to_vec())
        })
        .is_none());
        assert!(linux_image(|_, _| Some(b"image/png\n".to_vec())).is_none());
    }
    #[test]
    fn kitty_grant_list_then_one_read_and_deny() {
        let mut b = Bridge::default();
        let req = [b"5522".as_slice(), b"type=read:id=a!b", b"aW1hZ2UvcG5n"];
        b.osc(&req);
        assert!(String::from_utf8(b.take_replies(true).remove(0))
            .unwrap()
            .contains("status=EPERM:id=ab"));
        b.grant(Payload {
            image: Some(("image/png", vec![42; 5000])),
            text: None,
        });
        b.osc(&[b"5522", b"type=read", b"Lg=="]);
        let list = String::from_utf8(b.take_replies(true).remove(0)).unwrap();
        assert!(list.contains("mime=Lg==;aW1hZ2UvcG5n"));
        b.osc(&req);
        let response = String::from_utf8(b.take_replies(true).remove(0)).unwrap();
        assert_eq!(response.matches("status=DATA").count(), 2);
        assert!(response.contains("status=DONE"));
        b.osc(&req);
        assert!(String::from_utf8(b.take_replies(true).remove(0))
            .unwrap()
            .contains("EPERM"));
    }
    #[test]
    fn expired_and_cloned_grants_cannot_read() {
        let mut b = Bridge::default();
        b.grant(Payload {
            text: Some(b"private".to_vec()),
            image: None,
        });
        let mut cloned = b.clone();
        cloned.osc52(b"c");
        assert_eq!(
            cloned.take_replies(true),
            vec![b"\x1b]52;c;\x1b\\".to_vec()]
        );
        b.grant.as_mut().unwrap().0 = Instant::now() - TTL - Duration::from_secs(1);
        b.osc52(b"c");
        assert_eq!(b.take_replies(true), vec![b"\x1b]52;c;\x1b\\".to_vec()]);
    }
    #[test]
    fn focus_and_old_requests_cannot_read_clipboard() {
        let mut b = Bridge::default();
        b.osc52(b"c");
        b.grant(Payload {
            text: Some(b"hello".to_vec()),
            image: None,
        });
        assert!(b.take_replies(true).is_empty());
        b.osc52(b"c");
        assert_eq!(b.take_replies(false), vec![b"\x1b]52;c;\x1b\\".to_vec()]);
        b.grant(Payload {
            text: Some(b"hello".to_vec()),
            image: None,
        });
        b.osc52(b"c");
        assert_eq!(
            b.take_replies(true),
            vec![b"\x1b]52;c;aGVsbG8=\x1b\\".to_vec()]
        );
        b.osc52(b"c");
        assert_eq!(b.take_replies(true), vec![b"\x1b]52;c;\x1b\\".to_vec()]);
    }
}

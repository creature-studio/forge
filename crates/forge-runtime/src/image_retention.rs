//! Keep only paths created and authenticated by the image-attachment layer.
use crate::image_attachment::{cleanup, ImageOwner};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
#[derive(Default)]
pub struct RetainedImages(Vec<(ImageOwner, PathBuf, Instant)>);
impl RetainedImages {
    pub fn available(&mut self) -> bool {
        self.0.retain(|(owner, path, when)| {
            if when.elapsed() < Duration::from_secs(24 * 3600) {
                true
            } else {
                cleanup(*owner, path);
                false
            }
        });
        self.0.len() < 16
    }
    /// The caller already checked available() under the same exclusive borrow.
    pub fn retain(&mut self, owner: ImageOwner, path: PathBuf) {
        self.0.push((owner, path, Instant::now()));
    }
}
impl Drop for RetainedImages {
    fn drop(&mut self) {
        for (owner, path, _) in self.0.drain(..) {
            cleanup(owner, &path);
        }
    }
}

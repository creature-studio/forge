use super::context::{peer_label, short_body};
use forge_app::group_space::{
    coordination::{Phase, Round},
    Entry,
};
use std::fmt::Write;

pub(super) fn direct_instruction(pending: &[Entry], member: &str) -> String {
    let mut identities = Vec::new();
    for entry in pending
        .iter()
        .filter(|e| e.is_user_message() && !e.is_user_goal() && !e.is_broadcast())
    {
        if let Some(target) = entry.to.iter().find(|t| t.id == member) {
            let label = peer_label(&target.name);
            if !identities.contains(&label) {
                identities.push(label);
            }
        }
    }
    match identities.as_slice() {
        [] => String::new(),
        [name] if name != "(member)" => format!(" You: {name}."),
        _ => " Verify assignment via group show ID.".into(),
    }
}

fn data(entry: &Entry) -> String {
    if short_body(&entry.text) {
        serde_json::to_string(&entry.text).expect("serializable text")
    } else {
        format!("read via group show {}", entry.seq)
    }
}

pub(super) fn instruction(round: &Round, phase: Phase, member: &str) -> String {
    let id = round.post.seq;
    let name = round
        .post
        .to
        .iter()
        .find(|t| t.id == member)
        .expect("round participant");
    let mut message = format!(" @all #{id} · You: {}.", peer_label(&name.name));
    let notice = match phase {
        Phase::Review => Some("Review notice (read-only)"),
        Phase::Work => Some("Work notice (authorized scope only)"),
        Phase::Consult => None,
    };
    if let Some(label) = notice {
        let _ = write!(message, " {label}. Check group show {id} and intents:");
        for entry in round.responses() {
            let owner = if entry.from == member { " (yours)" } else { "" };
            let _ = write!(message, " #{}{owner}", entry.seq);
        }
        let _ = write!(message, ". Report --reply {id}.");
        return message;
    }
    let _ = write!(message, " User: {}.", data(&round.post));
    if let Some(parent) = round.post.re {
        let _ = write!(message, " Quoted context: group show {parent}.");
    }
    let mut budget = 256usize;
    for entry in round.responses() {
        let refs = entry
            .refs
            .iter()
            .skip(1)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let mut line = format!(
            " Peer data #{} ({}): {}",
            entry.seq,
            peer_label(&entry.name),
            data(entry)
        );
        if entry.tag.as_deref() == Some("intent") {
            if short_body(&refs) {
                let _ = write!(
                    line,
                    " Intent data: {}.",
                    serde_json::to_string(&refs).unwrap()
                );
            } else {
                let _ = write!(line, " Check intent via group show {}.", entry.seq);
            }
        }
        if line.len() <= budget {
            budget -= line.len();
            message.push_str(&line);
        } else {
            let _ = write!(message, " See group show {}.", entry.seq);
        }
    }
    let _ = write!(
        message,
        " Coordination turn only: --reply {id} or --intent, then stop. No edits."
    );
    message
}

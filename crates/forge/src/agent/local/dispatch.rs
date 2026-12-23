//! Worker startup and explicit resumption share a single guarded readiness check.
use super::*;
use forge_app::PromptState;
use forge_runtime::unix::Client;

fn connect(endpoint: &Endpoint, require_wake: bool) -> Result<Client> {
    let mut client = endpoint
        .connect_existing()?
        .context("runtime unavailable")?;
    let host = forge_runtime::launcher::ping(&mut client)?;
    ensure!(host.guarded_input && (!require_wake || host.agent_wake),
        "check forge runtime status: readiness requires guarded input and dispatch also requires Agent wake");
    Ok(client)
}

fn lock_request(store: &Store, id: &str) -> Result<File> {
    validate_id(id)?;
    let guard = store.lock_file(&format!("{id}.run.lock"))?;
    guard
        .try_lock()
        .map_err(|_| anyhow::anyhow!("task {id} launch or resume already in progress"))?;
    Ok(guard)
}

pub(super) fn start(
    endpoint: &Endpoint,
    sessions: &[SessionInfo],
    me: &SessionInfo,
    args: StartArgs,
) -> Result<serde_json::Value> {
    let mut client = connect(endpoint, false)?;
    let worker = crate::session::create_worker(
        &mut client,
        sessions,
        me,
        &args.profile,
        args.model.as_deref(),
        args.name.as_deref(),
    )?;
    let label = worker
        .display_name()
        .map(|n| format!("{n} ({})", worker.id))
        .unwrap_or_else(|| worker.id.clone());
    let result = wait_ready(&mut client, me, &worker, args.seconds, Some(0), || Ok(true))
        .with_context(|| format!("created Worker {label}; inspect before retrying"))?;
    let reason = match result {
        Readiness::Ready(_) => None,
        Readiness::Paused(reason) => Some(reason),
    };
    Ok(serde_json::json!({
        "worker_id": worker.id,
        "worker_name": worker.display_name(),
        "input": "not_sent",
        "ready": reason.is_none(),
        "reason": reason
    }))
}

pub(super) fn resume(
    endpoint: &Endpoint,
    store: &Store,
    sessions: &[SessionInfo],
    me: &SessionInfo,
    id: &str,
    seconds: u64,
) -> Result<serde_json::Value> {
    let _guard = lock_request(store, id)?;
    let task = store.controlled(id, me)?;
    let worker = identity(sessions, &task.worker)?;
    ensure!(
        workspace(worker)? == task.workspace
            && matches!(&worker.coordination,Some(forge_runtime::Coordination::Child{parent,..}) if parent==&me.id),
        "expected the original child Worker in this workspace"
    );
    ensure!(task.tracked && task.wake && task.file_report && store.state_path(id)?.try_exists()? && pending(&store.state(&task)?),
        "resume requires an unsent wake-enabled file task without an external blocker; inspect forge agent result {id}");
    let mut client = connect(endpoint, true)?;
    submit_when_ready(&mut client, store, me, worker, &task, seconds, None)
}

pub(super) fn launch(
    endpoint: &Endpoint,
    store: &Store,
    sessions: &[SessionInfo],
    me: &SessionInfo,
    args: RunArgs,
) -> Result<serde_json::Value> {
    let id = args.task_id.clone().unwrap_or_else(|| {
        format!(
            "run-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )
    });
    validate_id(&id)?;
    validate_text(&args.message)?;
    crate::session::prompt_packet(&args.message, false)?;
    if let Some(team) = &args.team {
        validate_id(team)?;
        read_context(&workspace(me)?, &format!(".forge/tasks/{team}/CONTEXT.md")).context(
            "read team context before launch; initialize the team with forge agent init-task",
        )?;
    }
    let mut client = connect(endpoint, true)?;
    let _guard = lock_request(store, &id)?;
    ensure!(
        !store.task_path(&id)?.try_exists()?,
        "task {id} already exists; inspect it with forge agent result {id}"
    );
    let worker = crate::session::create_worker(
        &mut client,
        sessions,
        me,
        &args.start.profile,
        args.start.model.as_deref(),
        args.start.name.as_deref(),
    )?;
    let label = worker
        .display_name()
        .map(|n| format!("{n} ({})", worker.id))
        .unwrap_or_else(|| worker.id.clone());
    dispatch(&mut client, store, me, &worker, &id, args).with_context(|| {
        format!("created Worker {label} for task {id}; inspect before retrying")
    })
}

fn dispatch(
    client: &mut Client,
    store: &Store,
    me: &SessionInfo,
    worker: &SessionInfo,
    id: &str,
    args: RunArgs,
) -> Result<serde_json::Value> {
    let mut task = make_task(me, worker, id.to_owned(), args.message)?;
    task.tracked = true;
    task.wake = true;
    task.file_report = true;
    if let Some(team) = args.team {
        task.use_team(team)?;
    }
    {
        let _journal = store.journal()?;
        store.get_or_register(&task, Phase::WaitingReady)?;
    }
    submit_when_ready(
        client,
        store,
        me,
        worker,
        &task,
        args.start.seconds,
        Some(0),
    )
}

fn pending(state: &Ledger) -> bool {
    matches!(state.phase, Phase::WaitingReady | Phase::NotSent)
        && !state.cancel_requested
        && !state
            .blocked_reason
            .as_deref()
            .is_some_and(|r| r.starts_with("external:"))
}

enum Readiness {
    Ready(Ready),
    Paused(&'static str),
}

struct Ready {
    epoch: u64,
    revision: u64,
    paste: bool,
}

// A new Worker must be untouched. Explicit resume samples a new baseline
// once, after the user has completed the native dialog in the same PTY.
fn wait_ready(
    client: &mut Client,
    me: &SessionInfo,
    worker: &SessionInfo,
    seconds: u64,
    mut baseline: Option<u64>,
    still_pending: impl Fn() -> Result<bool>,
) -> Result<Readiness> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut previous = None;
    while Instant::now() < deadline {
        if !still_pending()? {
            return Ok(Readiness::Paused("task_changed"));
        }
        let (response, bytes) = client.call(
            Request::PromptScreen {
                id: worker.id.clone(),
            },
            &[],
        )?;
        let Response::PromptScreen { epoch, frame } = response else {
            bail!("unexpected prompt response")
        };
        if frame.eof || frame.exit_code.is_some() {
            return Ok(Readiness::Paused("worker_exited"));
        }
        if epoch != *baseline.get_or_insert(epoch) {
            return Ok(Readiness::Paused("input_changed"));
        }
        let revision = frame.view.revision;
        match wake::prompt_state(worker, &frame, &bytes)? {
            PromptState::Blocked => return Ok(Readiness::Paused("agent_blocked")),
            PromptState::Failed => return Ok(Readiness::Paused("agent_error")),
            PromptState::Waiting => previous = None,
            PromptState::Ready if previous == Some(revision) => {
                let Response::Sessions(current) = client.call(Request::List, &[])?.0 else {
                    bail!("unexpected session list response")
                };
                if identity(&current, &me.id).is_err() {
                    return Ok(Readiness::Paused("controller_exited"));
                }
                if identity(&current, &worker.id).is_err() {
                    return Ok(Readiness::Paused("worker_exited"));
                }
                if Instant::now() >= deadline {
                    break;
                }
                return Ok(Readiness::Ready(Ready {
                    epoch,
                    revision,
                    paste: frame.view.bracketed_paste,
                }));
            }
            PromptState::Ready => previous = Some(revision),
        }
        std::thread::sleep(
            Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    Ok(Readiness::Paused("ready_timeout"))
}

fn submit_when_ready(
    client: &mut Client,
    store: &Store,
    me: &SessionInfo,
    worker: &SessionInfo,
    task: &Task,
    seconds: u64,
    baseline: Option<u64>,
) -> Result<serde_json::Value> {
    let readiness = wait_ready(client, me, worker, seconds, baseline, || {
        Ok(pending(&store.state(task)?))
    })?;
    let ready = match readiness {
        Readiness::Ready(ready) => ready,
        Readiness::Paused(reason) => {
            let _journal = store.journal()?;
            let mut state = store.state(task)?;
            if pending(&state)
                && reason != "task_changed"
                && state.blocked_reason.as_deref() != Some(reason)
            {
                state.blocked_reason = Some(reason.into());
                state.advance(state.phase, "startup_paused")?;
                store.save(task, &state)?;
            }
            let mut receipt = tracked_receipt(task, &state, !pending(&state));
            receipt["worker_id"] = worker.id.clone().into();
            receipt["worker_name"] = worker.display_name().into();
            receipt["reason"] = reason.into();
            return Ok(receipt);
        }
    };
    let mut receipt = submit_tracked(
        store,
        task,
        true,
        |attempt, path| {
            crate::session::task_packet(
                &task.prompt,
                &task.id,
                attempt,
                path,
                !task.context_files.is_empty(),
                task.wake,
                ready.paste,
            )
        },
        |packet| match client.call(
            Request::InputIfUnchanged {
                id: worker.id.clone(),
                epoch: ready.epoch,
                revision: ready.revision,
            },
            packet,
        ) {
            Ok((Response::InputQueued(true), _)) => Delivery::Queued,
            Ok((Response::InputQueued(false), _)) => Delivery::Changed,
            _ => Delivery::Unknown,
        },
    )?;
    receipt["worker_id"] = worker.id.clone().into();
    receipt["worker_name"] = worker.display_name().into();
    if receipt["phase"] == "not_sent" {
        receipt["reason"] = "prompt_changed".into();
    }
    Ok(receipt)
}

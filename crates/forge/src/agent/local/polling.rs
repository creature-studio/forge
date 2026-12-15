//! A disposable directory of empty markers. Only the ledger owns task state.
use super::*;

impl Store {
    fn poll_dir(&self) -> PathBuf {
        self.directory.join("pending-v1")
    }

    fn needs_poll(state: &Ledger) -> bool {
        state.phase.in_flight() || (!state.cancel_requested && Self::unread(state).is_some())
    }

    // The host imports pre-index ledgers once. Readers continue using the
    // mailbox until the complete directory is atomically installed.
    pub(super) fn initialize_polling(&self) -> Result<()> {
        let _guard = self.journal()?;
        let index = self.poll_dir();
        if index.try_exists()? {
            return Ok(());
        }
        let staging = tempfile::tempdir_in(&self.directory)?;
        for entry in fs::read_dir(&self.directory)? {
            let name = entry?.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".state.json")) else {
                continue;
            };
            // Preserve a candidate on a transient read failure.
            if !matches!(self.task(id).and_then(|task| self.state(&task)), Ok(state) if !Self::needs_poll(&state))
            {
                File::create_new(staging.path().join(name))?;
            }
        }
        File::open(staging.path())?.sync_all()?;
        fs::rename(staging.path(), index)?;
        File::open(&self.directory)?.sync_all()?;
        Ok(())
    }

    pub(super) fn poll_entries(&self) -> Result<fs::ReadDir> {
        match fs::read_dir(self.poll_dir()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(fs::read_dir(&self.directory)?)
            }
            entries => Ok(entries?),
        }
    }

    // Called under the journal lock. Insert before publishing a ledger and
    // remove only after commit, so interruption can only leave extra work.
    pub(super) fn poll_marker(&self, task: &Task, state: &Ledger) -> Result<Option<PathBuf>> {
        let index = self.poll_dir();
        if !index.try_exists()? {
            return Ok(None);
        }
        let marker = index.join(format!("{}.state.json", task.id));
        if !Self::needs_poll(state) {
            return Ok(Some(marker));
        }
        match File::create_new(&marker) {
            Ok(_) => File::open(index)?.sync_all()?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        Ok(None)
    }
}

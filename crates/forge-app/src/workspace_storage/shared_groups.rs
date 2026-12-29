//! One shared Group registry per workspace. The short transaction lock is
//! independent of the window's exclusive presentation/snapshot writer lease.
use super::*;
use crate::{
    embedded_terminal::RestorableTab,
    terminal_sessions::{RestorableGroup, SessionGroup},
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Seek, SeekFrom};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    inode: u64,
}
impl Stamp {
    fn of(path: &Path) -> Result<Self> {
        let m = fs::metadata(path)?;
        Ok(Self {
            modified: m.modified().ok(),
            len: m.len(),
            #[cfg(unix)]
            inode: {
                use std::os::unix::fs::MetadataExt;
                m.ino()
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Member {
    /// Sidebar placement ID differs from the context binding.
    placement: Option<u64>,
    tab: RestorableTab,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SharedGroups {
    groups: BTreeMap<u64, SessionGroup>,
    members: BTreeMap<String, Member>,
    offline: Vec<Member>,
    next_id: u64,
}

fn floor(root: &Path) -> Result<u64> {
    let mut next = 1u64;
    // Numeric orphan directories may have been allocated by an older window
    // without persisting its snapshot. Never allocate those IDs again.
    for dir in [root.join(".forge/contexts"), root.join(".forge/groups")] {
        match fs::read_dir(dir) {
            Ok(entries) => {
                for e in entries {
                    let e = e?;
                    if let Some(id) = e
                        .file_name()
                        .to_str()
                        .and_then(|name| name.parse::<u64>().ok())
                    {
                        next = next.max(id.checked_add(1).context("Group ID exhausted")?);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(next)
}

fn tab_record(mut tab: RestorableTab, names: &BTreeMap<String, u64>) -> Member {
    let placement = tab
        .sidebar_group
        .as_ref()
        .and_then(|name| names.get(name).copied());
    tab.sidebar_group = None;
    tab.sidebar_rank = None;
    tab.history = None;
    Member { placement, tab }
}

impl SharedGroups {
    fn from_snapshot(group: &RestorableGroup) -> Result<Self> {
        let mut out = Self {
            next_id: group.next_group_id.max(1),
            ..Self::default()
        };
        let mut names = BTreeMap::new();
        for g in &group.groups {
            anyhow::ensure!(g.id > 0 && g.context_id() > 0, "Invalid Group identity");
            anyhow::ensure!(
                names.insert(g.name.clone(), g.id).is_none(),
                "Duplicate Group name"
            );
            let mut g = g.clone();
            // Window collapse/order is not shared; immutable id acts as a
            // stable default for a newly observed group.
            g.rank = g.id;
            g.collapsed = false;
            out.next_id = out.next_id.max(
                g.id.max(g.context_id())
                    .checked_add(1)
                    .context("Group ID exhausted")?,
            );
            anyhow::ensure!(
                out.groups.insert(g.id, g).is_none(),
                "Duplicate Group identity"
            );
        }
        for tab in &group.tabs {
            let record = tab_record(tab.clone(), &names);
            if let Some(id) = record.tab.context_binding.id() {
                out.next_id = out
                    .next_id
                    .max(id.checked_add(1).context("Group ID exhausted")?);
            }
            if let Some(id) = record.tab.runtime_id.clone() {
                anyhow::ensure!(
                    out.members.insert(id, record).is_none(),
                    "Duplicate runtime identity"
                );
            } else {
                out.offline.push(record);
            }
        }
        // Non-runtime local descriptors have no globally stable identity.
        // Treat their exact collection as one compare-and-swap field.
        out.offline
            .sort_by_key(|m| serde_json::to_string(&m.tab).unwrap_or_default());
        Ok(out)
    }

    pub(super) fn to_snapshot(&self) -> RestorableGroup {
        let mut group = RestorableGroup {
            groups: self.groups.values().cloned().collect(),
            next_group_id: self.next_id,
            ..RestorableGroup::default()
        };
        for member in self.members.values().chain(self.offline.iter()) {
            let mut tab = member.tab.clone();
            tab.sidebar_group = member
                .placement
                .and_then(|id| self.groups.get(&id).map(|g| g.name.clone()));
            group.tabs.push(tab);
        }
        group.named_groups = group.groups.iter().map(|g| g.name.clone()).collect();
        group
    }

    /// Overlay only the shared fields, preserving local pane settings, rank,
    /// histories and selected tab. Newly observed members become dormant
    /// descriptors; no process is started, killed, or attached here.
    pub(super) fn overlay(&self, mut local: RestorableGroup) -> RestorableGroup {
        let mut next_rank = local
            .groups
            .iter()
            .map(|g| g.rank)
            .chain(local.tabs.iter().filter_map(|t| t.sidebar_rank))
            .max()
            .map_or(0, |r| r.saturating_add(1));
        let mut groups = Vec::new();
        for shared in self.groups.values() {
            let mut g = shared.clone();
            if let Some(old) = local.groups.iter().find(|g| g.id == shared.id) {
                g.rank = old.rank;
                g.collapsed = old.collapsed;
            } else {
                g.rank = next_rank;
                next_rank = next_rank.saturating_add(1);
            }
            groups.push(g);
        }
        let mut tabs = Vec::new();
        let mut old_tabs = std::mem::take(&mut local.tabs);
        let local_names: BTreeMap<_, _> = local
            .groups
            .iter()
            .map(|g| (g.name.clone(), g.id))
            .collect();
        for record in self.members.values().chain(self.offline.iter()) {
            let mut tab = record.tab.clone();
            let index = if let Some(id) = &tab.runtime_id {
                old_tabs
                    .iter()
                    .position(|old| old.runtime_id.as_ref() == Some(id))
            } else {
                old_tabs.iter().position(|old| {
                    old.runtime_id.is_none() && tab_record(old.clone(), &local_names) == *record
                })
            };
            if let Some(index) = index {
                let old = old_tabs.remove(index);
                tab.history = old.history;
                tab.sidebar_rank = old.sidebar_rank;
            } else {
                tab.sidebar_rank = Some(next_rank);
                next_rank = next_rank.saturating_add(1);
            }
            tab.sidebar_group = record
                .placement
                .and_then(|id| self.groups.get(&id).map(|g| g.name.clone()));
            tabs.push(tab);
        }
        local.groups = groups;
        local.tabs = tabs;
        local.next_group_id = self.next_id;
        local.named_groups = local.groups.iter().map(|g| g.name.clone()).collect();
        local.collapsed_groups = local
            .groups
            .iter()
            .filter(|g| g.collapsed)
            .map(|g| g.name.clone())
            .collect();
        local
    }

    fn merge(mut self, base: &Self, desired: &Self) -> Result<Self> {
        // Per-identity optimistic compare-and-swap: disjoint window edits
        // commute, conflicting/stale edits fail before any partial write.
        for id in base
            .groups
            .keys()
            .chain(desired.groups.keys())
            .copied()
            .collect::<BTreeSet<_>>()
        {
            let before = base.groups.get(&id);
            let after = desired.groups.get(&id);
            if before == after {
                continue;
            }
            anyhow::ensure!(
                self.groups.get(&id) == before,
                "Group {id} changed in another window"
            );
            if let Some(g) = after {
                if before.is_none() {
                    anyhow::ensure!(
                        id >= self.next_id,
                        "Group ID already allocated in another window"
                    );
                }
                self.groups.insert(id, g.clone());
            } else {
                self.groups.remove(&id);
            }
        }
        for id in base
            .members
            .keys()
            .chain(desired.members.keys())
            .cloned()
            .collect::<BTreeSet<_>>()
        {
            let before = base.members.get(&id);
            let after = desired.members.get(&id);
            if before == after {
                continue;
            }
            if self.members.get(&id) != before {
                // The runtime long-poll may discover a just-launched Agent
                // from another window before its initiator commits the join.
                // An unbound observational descriptor must not veto that
                // exact runtime's first join or overwrite a completed join.
                if let (None, Some(observed), Some(planned)) =
                    (before, self.members.get_mut(&id), after)
                {
                    let same_launch = observed.tab.runtime_id == planned.tab.runtime_id
                        && observed.tab.profile_id == planned.tab.profile_id
                        && observed.tab.initial_cwd == planned.tab.initial_cwd;
                    let observed_unbound =
                        observed.placement.is_none() && observed.tab.context_binding.id().is_none();
                    let planned_unbound =
                        planned.placement.is_none() && planned.tab.context_binding.id().is_none();
                    if same_launch && observed_unbound && !planned_unbound {
                        observed.placement = planned.placement;
                        observed.tab.context_binding = planned.tab.context_binding;
                        continue;
                    } else if same_launch && planned_unbound {
                        // A stale passive observer never clears actual placement/binding.
                        continue;
                    } else if observed == planned {
                        continue;
                    }
                }
                anyhow::bail!("Agent membership changed in another window");
            }
            if let Some(m) = after {
                self.members.insert(id, m.clone());
            } else {
                self.members.remove(&id);
            }
        }
        if base.offline != desired.offline {
            anyhow::ensure!(
                self.offline == base.offline,
                "Saved entries changed in another window"
            );
            self.offline = desired.offline.clone();
        }
        let names: BTreeSet<_> = self.groups.values().map(|g| &g.name).collect();
        anyhow::ensure!(
            names.len() == self.groups.len(),
            "A Group with this name already exists"
        );
        // Removing a group only removes placement. Its context bindings remain
        // valid as before; a newly created same-name Group is a distinct ID.
        // A concurrent new join into the removed group rejects the mutation
        // instead of silently stealing or detaching its member.
        for m in self.members.values().chain(self.offline.iter()) {
            anyhow::ensure!(
                m.placement.is_none_or(|id| self.groups.contains_key(&id)),
                "Group membership changed or Group was deleted"
            );
        }
        self.next_id = self.next_id.max(desired.next_id);
        Ok(self)
    }
}

impl Store {
    fn registry_path(&self, root: &Path) -> Result<(PathBuf, PathBuf)> {
        let (identity, path) = self.identity(root)?;
        Ok((identity, path.with_file_name("groups.json")))
    }

    fn read_shared(path: &Path, root: &Path) -> Result<Option<SharedGroups>> {
        let Some(value): Option<TerminalSnapshot> = read_json(path, MAX_TERMINAL_BYTES)? else {
            return Ok(None);
        };
        anyhow::ensure!(
            value.version == VERSION && value.root == root,
            "Group state identity/version mismatch"
        );
        anyhow::ensure!(
            value
                .group
                .tabs
                .iter()
                .all(|t| t.sidebar_group.as_ref().is_none_or(|name| value
                    .group
                    .groups
                    .iter()
                    .any(|g| &g.name == name))),
            "Group registry names a missing placement"
        );
        Ok(Some(SharedGroups::from_snapshot(&value.group)?))
    }

    fn write_shared(path: &Path, root: &Path, shared: &SharedGroups) -> Result<()> {
        let bytes = serde_json::to_vec(&TerminalSnapshot {
            version: VERSION,
            root: root.to_owned(),
            group: shared.to_snapshot(),
        })?;
        anyhow::ensure!(
            bytes.len() as u64 <= MAX_TERMINAL_BYTES,
            "Group state too large"
        );
        write_bytes(path, &bytes)
    }

    fn transaction_lock(path: &Path) -> Result<File> {
        let parent = path.parent().context("Group state parent unavailable")?;
        fs::create_dir_all(parent)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(parent.join("groups.lock"))?;
        // No UI lifetime lock: only the short read/validate/replace transaction.
        for _ in 0..10 {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        anyhow::bail!("Group state is busy; retry")
    }

    fn load_locked(&self, root: &Path, path: &Path, marker: &mut File) -> Result<SharedGroups> {
        // Windows locks are mandatory across distinct file handles. Read and
        // initialize the migration marker using the handle holding this lock.
        if let Some(shared) = Self::read_shared(path, root)? {
            if marker.metadata()?.len() == 0 {
                marker.seek(SeekFrom::Start(0))?;
                marker.write_all(b"initialized-v1")?;
                marker.sync_all()?;
            }
            return Ok(shared);
        }
        anyhow::ensure!(
            marker.metadata()?.len() == 0,
            "Shared Group registry missing after migration; left old snapshot unchanged"
        );
        // One-time migration from the previous authoritative snapshot. Never
        // use it as fallback after a registry exists, even if malformed.
        let mut legacy = self.load_legacy_tabs(root)?;
        let mut terminals = terminal_sessions::TerminalSessions::default();
        terminals.restore_descriptors(root, legacy);
        legacy = terminals
            .snapshot_groups(false)
            .remove(root)
            .unwrap_or_default();
        crate::group_context::import_bindings(&mut legacy);
        let mut shared = SharedGroups::from_snapshot(&legacy)?;
        shared.next_id = shared.next_id.max(floor(root)?);
        // Reserve one-way initialization before committing the new authority;
        // interruption during migration fails closed rather than importing
        // conflicting data. The legacy snapshot remains intact for recovery.
        marker.seek(SeekFrom::Start(0))?;
        marker.write_all(b"initialized-v1")?;
        marker.sync_all()?;
        Self::write_shared(path, root, &shared)?;
        Ok(shared)
    }

    pub(super) fn shared_placement_exists(
        &self,
        root: &Path,
        id: u64,
        context: u64,
    ) -> Result<bool> {
        let (root, path) = self.registry_path(root)?;
        let mut lock = Self::transaction_lock(&path)?;
        let shared = self.load_locked(&root, &path, &mut lock)?;
        Ok(shared
            .groups
            .get(&id)
            .is_some_and(|g| g.context_id() == context))
    }

    pub(super) fn load_shared_groups(&self, root: &Path) -> Result<SharedGroups> {
        let (root, path) = self.registry_path(root)?;
        let mut lock = Self::transaction_lock(&path)?;
        let shared = self.load_locked(&root, &path, &mut lock)?;
        self.shared_baselines
            .lock()
            .unwrap()
            .insert(root, (shared.clone(), Stamp::of(&path)?));
        Ok(shared)
    }

    pub(super) fn read_group_tabs(&self, root: &Path) -> Result<RestorableGroup> {
        let (root, path) = self.registry_path(root)?;
        if let Some(current) = Self::read_shared(&path, &root)? {
            return Ok(current.to_snapshot());
        }
        let mut lock = Self::transaction_lock(&path)?;
        Ok(self.load_locked(&root, &path, &mut lock)?.to_snapshot())
    }

    pub(super) fn shared_groups_changed(&self, root: &Path) -> bool {
        let Ok((root, path)) = self.registry_path(root) else {
            return false;
        };
        let Ok(stamp) = Stamp::of(&path) else {
            return true;
        };
        self.shared_baselines
            .lock()
            .unwrap()
            .get(&root)
            .is_none_or(|(_, old)| *old != stamp)
    }

    pub(super) fn save_shared_groups(
        &self,
        root: &Path,
        snapshot: &RestorableGroup,
    ) -> Result<SharedGroups> {
        let (root, path) = self.registry_path(root)?;
        let mut lock = Self::transaction_lock(&path)?;
        let mut current = self.load_locked(&root, &path, &mut lock)?;
        let desired = SharedGroups::from_snapshot(snapshot)?;
        if desired
            .groups
            .keys()
            .any(|id| !current.groups.contains_key(id))
        {
            let next = current.next_id.max(floor(&root)?);
            if next != current.next_id {
                current.next_id = next;
                Self::write_shared(&path, &root, &current)?;
            }
        }
        let base = self
            .shared_baselines
            .lock()
            .unwrap()
            .get(&root)
            .map(|(s, _)| s.clone())
            .unwrap_or_default();
        let merged = current.clone().merge(&base, &desired)?;
        // Once reserved, never reuse numeric directories, even across older
        // orphaned histories. UI create uses the current monotonic floor.
        if merged != current {
            Self::write_shared(&path, &root, &merged)?;
        }
        self.shared_baselines
            .lock()
            .unwrap()
            .insert(root, (merged.clone(), Stamp::of(&path)?));
        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group_context::Binding;
    fn fixture() -> (tempfile::TempDir, PathBuf, Store, Store) {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        fs::create_dir(&project).unwrap();
        let one = Store::new(temp.path().join("prefs"));
        let two = Store::new(temp.path().join("prefs"));
        (temp, project, one, two)
    }
    fn create(s: &mut RestorableGroup, name: &str) -> u64 {
        let id = s.next_group_id.max(1);
        s.next_group_id = id + 1;
        s.groups.push(SessionGroup {
            id,
            name: name.into(),
            rank: 0,
            collapsed: false,
            shared_context: None,
        });
        id
    }
    fn member(id: &str, group: &str, binding: u64, root: &Path) -> RestorableTab {
        serde_json::from_value(serde_json::json!({
            "runtime_id":id,"context_binding":{"bound":binding},
            "profile_id":"agent:codex","sidebar_group":group,
            "label":"test agent","initial_cwd":root,"reported_cwd":null
        }))
        .unwrap()
    }
    #[test]
    fn second_window_creates_and_binds_without_window_writer_lease() {
        let (_tmp, root, mut first, mut second) = fixture();
        first.claim(&root).unwrap();
        assert!(second.claim(&root).is_err());
        let _a = first.load_tabs(&root).unwrap();
        let mut b = second.load_tabs(&root).unwrap();
        let id = create(&mut b, "same");
        b.tabs.push(member("agent-original", "same", id, &root));
        second.save_shared_groups(&root, &b).unwrap();
        let a = first.load_tabs(&root).unwrap();
        assert_eq!(a.groups[0].id, id);
        assert_eq!(a.tabs[0].context_binding, Binding::Bound(id));
        let mut b = second.load_tabs(&root).unwrap();
        // Dissolve, retaining original context independently.
        b.groups.clear();
        b.tabs[0].sidebar_group = None;
        second.save_shared_groups(&root, &b).unwrap();
        let mut b = second.load_tabs(&root).unwrap();
        let new_id = create(&mut b, "same");
        assert!(new_id > id);
        b.tabs.push(member("agent-new", "same", new_id, &root));
        second.save_shared_groups(&root, &b).unwrap();
        let a = first.load_tabs(&root).unwrap();
        assert_eq!(a.groups[0].id, new_id);
        let old = a
            .tabs
            .iter()
            .find(|t| t.runtime_id.as_deref() == Some("agent-original"))
            .unwrap();
        assert_eq!(old.context_binding, Binding::Bound(id));
        assert_eq!(old.sidebar_group, None);
        assert_eq!(
            a.tabs
                .iter()
                .find(|t| t.runtime_id.as_deref() == Some("agent-new"))
                .unwrap()
                .context_binding,
            Binding::Bound(new_id)
        );
    }
    #[test]
    fn stale_group_changes_conflict_but_unrelated_changes_merge() {
        let (_tmp, root, first, second) = fixture();
        let mut a = first.load_tabs(&root).unwrap();
        let id1 = create(&mut a, "one");
        let id2 = create(&mut a, "two");
        first.save_shared_groups(&root, &a).unwrap();
        let mut a = first.load_tabs(&root).unwrap();
        let mut b = second.load_tabs(&root).unwrap();
        a.groups.iter_mut().find(|g| g.id == id1).unwrap().name = "renamed".into();
        first.save_shared_groups(&root, &a).unwrap();
        b.groups.iter_mut().find(|g| g.id == id2).unwrap().name = "second".into();
        second.save_shared_groups(&root, &b).unwrap();
        let a = first.load_tabs(&root).unwrap();
        assert!(a.groups.iter().any(|g| g.name == "renamed"));
        assert!(a.groups.iter().any(|g| g.name == "second"));
        let mut a = first.load_tabs(&root).unwrap();
        let mut b = second.load_tabs(&root).unwrap();
        a.groups.retain(|g| g.id != id1);
        first.save_shared_groups(&root, &a).unwrap();
        b.groups.iter_mut().find(|g| g.id == id1).unwrap().name = "stale".into();
        assert!(second.save_shared_groups(&root, &b).is_err());
        assert!(!first
            .load_tabs(&root)
            .unwrap()
            .groups
            .iter()
            .any(|g| g.id == id1));
    }
    #[test]
    fn stale_close_or_rename_does_not_remove_recreated_same_name() {
        let (_tmp, root, first, second) = fixture();
        let mut a = first.load_tabs(&root).unwrap();
        let old_id = create(&mut a, "same");
        a.tabs.push(member("old-runtime", "same", old_id, &root));
        first.save_shared_groups(&root, &a).unwrap();
        let mut stale = second.load_tabs(&root).unwrap();
        let mut a = first.load_tabs(&root).unwrap();
        a.groups[0].name = "renamed".into();
        a.tabs[0].sidebar_group = Some("renamed".into());
        let new_id = create(&mut a, "same");
        a.tabs.push(member("new-runtime", "same", new_id, &root));
        first.save_shared_groups(&root, &a).unwrap();
        stale.groups.clear();
        stale.tabs.clear();
        assert!(second.save_shared_groups(&root, &stale).is_err());
        let current = first.load_tabs(&root).unwrap();
        assert!(current
            .groups
            .iter()
            .any(|g| g.id == old_id && g.name == "renamed"));
        assert!(current
            .groups
            .iter()
            .any(|g| g.id == new_id && g.name == "same"));
        assert_eq!(
            current
                .tabs
                .iter()
                .find(|t| t.runtime_id.as_deref() == Some("new-runtime"))
                .unwrap()
                .context_binding,
            Binding::Bound(new_id)
        );
        assert_eq!(current.tabs.len(), 2);
    }

    #[test]
    fn observing_new_runtime_does_not_steal_first_binding() {
        let (_tmp, root, first, second) = fixture();
        let mut a = first.load_tabs(&root).unwrap();
        let gid = create(&mut a, "team");
        first.save_shared_groups(&root, &a).unwrap();
        let mut a = first.load_tabs(&root).unwrap();
        let mut b = second.load_tabs(&root).unwrap();
        let attached = member("new-runtime", "team", gid, &root);
        let mut observed = attached.clone();
        observed.sidebar_group = None;
        observed.context_binding = Binding::Unbound;
        b.tabs.push(observed);
        second.save_shared_groups(&root, &b).unwrap();
        a.tabs.push(attached);
        first.save_shared_groups(&root, &a).unwrap();
        assert_eq!(
            second.load_tabs(&root).unwrap().tabs[0].context_binding,
            Binding::Bound(gid)
        );
    }

    #[test]
    fn initializes_and_repairs_marker_using_the_held_file_lock() {
        let (_tmp, root, first, second) = fixture();
        let (root, path) = first.registry_path(&root).unwrap();
        let mut marker = Store::transaction_lock(&path).unwrap();
        let initial = first.load_locked(&root, &path, &mut marker).unwrap();
        let mut contents = Vec::new();
        marker.seek(SeekFrom::Start(0)).unwrap();
        marker.read_to_end(&mut contents).unwrap();
        assert_eq!(contents, b"initialized-v1");

        // Simulate an existing registry whose marker is blank. Keep the
        // original file locked and leave its cursor at the prior end.
        marker.set_len(0).unwrap();
        let recovered = second.load_locked(&root, &path, &mut marker).unwrap();
        assert_eq!(recovered, initial);
        contents.clear();
        marker.seek(SeekFrom::Start(0)).unwrap();
        marker.read_to_end(&mut contents).unwrap();
        assert_eq!(contents, b"initialized-v1");
        drop(marker);

        // Once initialized, losing the registry never resurrects old data.
        fs::remove_file(&path).unwrap();
        assert!(second.load_group_tabs(&root).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn one_time_migration_counts_orphan_and_refuses_corrupt_authority() {
        let (_tmp, root, mut first, second) = fixture();
        first.claim(&root).unwrap();
        fs::create_dir_all(root.join(".forge/contexts/22")).unwrap();
        let mut old = RestorableGroup::default();
        let id = create(&mut old, "legacy");
        old.tabs.push(member("legacy-agent", "legacy", id, &root));
        first.save_tabs(&root, old.clone()).unwrap();
        let got = first.load_tabs(&root).unwrap();
        assert_eq!(got.next_group_id, 23);
        assert_eq!(got.groups[0].id, id);
        // Old window overwrites its legacy presentation snapshot, which must
        // not become authority again.
        old.groups[0].name = "stale".into();
        first.save_tabs(&root, old).unwrap();
        assert_eq!(second.load_tabs(&root).unwrap().groups[0].name, "legacy");
        let path = first.terminal_snapshot_path(&root).unwrap();
        fs::write(&path, b"broken").unwrap();
        assert!(second.load_group_tabs(&root).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        fs::remove_file(&path).unwrap();
        assert!(second.load_group_tabs(&root).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn existing_authority_survives_missing_or_corrupt_window_snapshot() {
        let (_tmp, root, first, second) = fixture();
        let mut a = first.load_tabs(&root).unwrap();
        let id = create(&mut a, "authoritative");
        a.tabs.push(member("runtime-x", "authoritative", id, &root));
        first.save_shared_groups(&root, &a).unwrap();
        let legacy = first
            .identity(&root)
            .unwrap()
            .1
            .with_file_name("terminals.json");
        fs::write(&legacy, b"broken local presentation").unwrap();
        let loaded = second.load_tabs(&root).unwrap();
        assert_eq!(loaded.groups[0].id, id);
        assert_eq!(loaded.tabs[0].context_binding, Binding::Bound(id));
        assert_eq!(fs::read(&legacy).unwrap(), b"broken local presentation");
        fs::remove_file(&legacy).unwrap();
        assert_eq!(second.load_tabs(&root).unwrap().groups[0].id, id);
    }
}

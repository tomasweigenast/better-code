//! Whether what is remembered can still be trusted: the files that a memory
//! names, compared with how they were when it was last taken for true.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use bc_domain::memory::{FILE_BYTES, FILES_MAX, Similar, is_unused, named_files};
use bc_proto::{Folder, Memory, MemoryId, Project, ProjectId, Proposal, now};
use bc_store::{MemoryFile, MemoryUse};

use crate::{Core, log};

impl Core {
    /// Notes the files of what was just written, in one project or in all. The
    /// memories work without it, so what goes wrong is only logged.
    pub(crate) fn note_files(&self, project: Option<ProjectId>) {
        let note = || -> Result<()> {
            for memory in self.store.memories_without_files(project)? {
                let files = files_of(&self.store.project(memory.project)?, &memory);
                self.store.note_memory_files(&memory, &files)?;
            }
            Ok(())
        };
        if let Err(e) = note() {
            log!("the files of the memories: {e:#}");
        }
    }

    /// The same for all when the core starts, without making anybody wait.
    pub(crate) fn note_old_files(self: &Arc<Self>) {
        let core = Arc::clone(self);
        std::thread::spawn(move || core.note_files(None));
    }

    /// The files of a memory that is still true are right as they are now.
    pub(super) fn confirm(&self, memory: &Memory) -> Result<()> {
        let files = files_of(&self.store.project(memory.project)?, memory);
        self.store.confirm_memory(memory, &files)
    }

    /// The proposals, each next to the saved memories about the same.
    pub(super) fn with_similar(
        &self,
        project: ProjectId,
        mut proposals: Vec<Proposal>,
    ) -> Result<Vec<Proposal>> {
        if proposals.is_empty() {
            return Ok(proposals);
        }
        let memories = self.store.memories(project, None)?;
        let similar = Similar::new(&memories);
        for proposal in &mut proposals {
            proposal.similar = similar.to(&proposal.draft).into_iter().cloned().collect();
            self.compare_files(project, &mut proposal.similar)?;
        }
        Ok(proposals)
    }

    /// Counts what an agent or a session was told. The work goes on without it.
    pub(super) fn used(&self, memories: &[MemoryId], how: MemoryUse) {
        if let Err(e) = self.store.add_memory_uses(memories, how) {
            log!("counting the uses of the memories: {e:#}");
        }
    }

    /// Says whether these memories can still be trusted.
    pub(super) fn with_trust(&self, project: ProjectId, memories: &mut [Memory]) -> Result<()> {
        self.compare_files(project, memories)?;
        let uses = self.store.memory_uses(project)?;
        for Memory { id, trust, .. } in memories {
            let Some(uses) = uses.get(id) else { continue };
            trust.shown = uses.shown;
            trust.last_shown = uses.last;
            trust.unused = is_unused(uses.shown, uses.since, now());
        }
        Ok(())
    }

    pub(super) fn trusted(&self, memory: Memory) -> Result<Memory> {
        let mut one = [memory];
        self.with_trust(one[0].project, &mut one)?;
        let [memory] = one;
        Ok(memory)
    }

    /// Which of their files changed since they were noted.
    fn compare_files(&self, project: ProjectId, memories: &mut [Memory]) -> Result<()> {
        let project = self.store.project(project)?;
        for memory in memories {
            memory.trust.changed_files = self.changed_files(&project, memory.id)?;
        }
        Ok(())
    }

    pub(super) fn changed_files(&self, project: &Project, memory: MemoryId) -> Result<Vec<String>> {
        let files = self.store.memory_files(memory)?.into_iter();
        let changed = files.filter_map(|file| {
            let folder = project.folders.iter().find(|folder| folder.id == file.folder)?;
            let is_same = hash_of(&folder.path, &file.path).is_some_and(|hash| hash == file.hash);
            (!is_same).then(|| match project.folders.len() {
                1 => file.path,
                _ => format!("{}/{}", folder.alias, file.path),
            })
        });
        Ok(changed.collect())
    }
}

/// The files of the project that a memory names, as they are now.
fn files_of(project: &Project, memory: &Memory) -> Vec<MemoryFile> {
    let mut files: Vec<MemoryFile> = vec![];
    let text = format!("{}\n{}", memory.draft.title, memory.draft.content);
    for name in named_files(&text) {
        let Some(file) = find(project, memory, &name) else { continue };
        if !files.iter().any(|known| (known.folder, &known.path) == (file.folder, &file.path)) {
            files.push(file);
        }
        if files.len() == FILES_MAX {
            break;
        }
    }
    files
}

/// Where a file is: in the folder of the memory, or in the first one that has
/// it, the primary one before the others. A path can start with the name of its
/// folder.
fn find(project: &Project, memory: &Memory, name: &str) -> Option<MemoryFile> {
    let mut folders: Vec<&Folder> = match memory.draft.folder {
        Some(id) => project.folders.iter().filter(|folder| folder.id == id).collect(),
        None => project.folders.iter().collect(),
    };
    folders.sort_by_key(|folder| !folder.primary);
    folders.into_iter().find_map(|folder| {
        let inside = Path::new(name).strip_prefix(&folder.path).ok().and_then(Path::to_str);
        let from_alias = name.strip_prefix(&*folder.alias).and_then(|rest| rest.strip_prefix('/'));
        [Some(name), inside, from_alias].into_iter().flatten().find_map(|path| {
            let hash = hash_of(&folder.path, path)?;
            Some(MemoryFile { folder: folder.id, path: path.to_owned(), hash })
        })
    })
}

/// What a file has, in a few characters. Nothing if it is not a file of the
/// folder, also through a link, or if it is too large to look at.
fn hash_of(folder: &Path, path: &str) -> Option<String> {
    let file = folder.join(path).canonicalize().ok()?;
    let about = file.metadata().ok()?;
    if !file.starts_with(folder.canonicalize().ok()?) || !about.is_file() || about.len() > FILE_BYTES {
        return None;
    }
    let bytes = fs::read(file).ok()?;
    // FNV-1a: it is kept for years, and the hasher of Rust can change.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    Some(format!("{hash:016x}-{}", bytes.len()))
}

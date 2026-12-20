use crate::domain::{Bot, Project, ProjectEvent, Task};
use crate::graph::fnv1a64;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotsFile {
    pub schema_version: u32,
    #[serde(default)]
    pub bots: Vec<Bot>,
}

fn invalid_data<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// File-system layout (matches DESIGN-bot-project.md §3):
///
/// ```text
/// <root>/
///   bots.json
///   projects/<projectId>/
///     project.json
///     tasks.jsonl
///     events.jsonl
///     summary.md
///     artifacts/<taskId>-<attempt>.md
/// ```
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn bots_path(&self) -> PathBuf {
        self.root.join("bots.json")
    }

    pub fn project_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("projects").join(project_id)
    }

    // -- bots ---------------------------------------------------------------

    pub fn load_bots(&self) -> io::Result<Vec<Bot>> {
        let p = self.bots_path();
        if !p.exists() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(p)?;
        let f: BotsFile = serde_json::from_str(&text).map_err(invalid_data)?;
        Ok(f.bots)
    }

    pub fn save_bots(&self, bots: &[Bot]) -> io::Result<()> {
        let f = BotsFile {
            schema_version: 1,
            bots: bots.to_vec(),
        };
        let text = serde_json::to_string_pretty(&f).map_err(invalid_data)?;
        atomic_write(&self.bots_path(), text.as_bytes())
    }

    // -- project ------------------------------------------------------------

    pub fn save_project(&self, project: &Project) -> io::Result<()> {
        let dir = self.project_dir(&project.id);
        fs::create_dir_all(dir.join("artifacts"))?;
        let text = serde_json::to_string_pretty(project).map_err(invalid_data)?;
        atomic_write(&dir.join("project.json"), text.as_bytes())
    }

    pub fn load_project(&self, project_id: &str) -> io::Result<Project> {
        let p = self.project_dir(project_id).join("project.json");
        let text = fs::read_to_string(p)?;
        serde_json::from_str(&text).map_err(invalid_data)
    }

    pub fn append_event(&self, project_id: &str, ev: &ProjectEvent) -> io::Result<()> {
        append_jsonl(&self.project_dir(project_id).join("events.jsonl"), ev)
    }

    pub fn read_events(&self, project_id: &str) -> io::Result<Vec<ProjectEvent>> {
        read_jsonl(&self.project_dir(project_id).join("events.jsonl"))
    }

    pub fn append_task(&self, project_id: &str, t: &Task) -> io::Result<()> {
        append_jsonl(&self.project_dir(project_id).join("tasks.jsonl"), t)
    }

    pub fn read_tasks(&self, project_id: &str) -> io::Result<Vec<Task>> {
        read_jsonl(&self.project_dir(project_id).join("tasks.jsonl"))
    }

    // -- cooperative cancellation -------------------------------------------
    //
    // A project step runs on a blocking thread inside one Tauri command (`project_start`), while
    // `project_cancel` is a *different* command with its own `Executor`. The cancel request
    // therefore travels through the project directory: `request_cancel` drops `cancel.flag`, the
    // running executor polls it before every dispatch (and between `bot_pool` workers), applies
    // `GraphInput::Cancel` to its own in-memory state and clears the flag.

    pub fn cancel_flag_path(&self, project_id: &str) -> PathBuf {
        self.project_dir(project_id).join("cancel.flag")
    }

    pub fn request_cancel(&self, project_id: &str) -> io::Result<()> {
        fs::create_dir_all(self.project_dir(project_id))?;
        atomic_write(&self.cancel_flag_path(project_id), b"1")
    }

    pub fn cancel_requested(&self, project_id: &str) -> bool {
        self.cancel_flag_path(project_id).exists()
    }

    pub fn clear_cancel(&self, project_id: &str) -> io::Result<()> {
        match fs::remove_file(self.cancel_flag_path(project_id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn write_artifact(
        &self,
        project_id: &str,
        task_id: &str,
        attempt: u32,
        text: &str,
    ) -> io::Result<PathBuf> {
        let dir = self.project_dir(project_id).join("artifacts");
        fs::create_dir_all(&dir)?;
        let p = dir.join(format!("{}-{attempt}.md", safe_component(task_id)));
        atomic_write(&p, text.as_bytes())?;
        Ok(p)
    }

    /// Like `write_artifact`, but names the file `{task_id}-{tag}-{attempt}.md`.
    /// Used by fan-out nodes (`bot_pool`) so each worker keeps its own reply on disk.
    pub fn write_artifact_tagged(
        &self,
        project_id: &str,
        task_id: &str,
        tag: &str,
        attempt: u32,
        text: &str,
    ) -> io::Result<PathBuf> {
        let dir = self.project_dir(project_id).join("artifacts");
        fs::create_dir_all(&dir)?;
        let p = dir.join(format!(
            "{}-{}-{attempt}.md",
            safe_component(task_id),
            safe_component(tag)
        ));
        atomic_write(&p, text.as_bytes())?;
        Ok(p)
    }

    /// P8.36: binary artifact named `{task_id}-{tag}-{attempt}.{ext}` (video / audio / image).
    /// `ext` goes through `safe_artifact_ext` so a bad config cannot drop an executable file
    /// into `artifacts/`.
    pub fn write_artifact_bytes(
        &self,
        project_id: &str,
        task_id: &str,
        tag: &str,
        attempt: u32,
        ext: &str,
        bytes: &[u8],
    ) -> io::Result<PathBuf> {
        let ext = safe_artifact_ext(ext);
        let dir = self.project_dir(project_id).join("artifacts");
        fs::create_dir_all(&dir)?;
        let p = dir.join(format!(
            "{}-{}-{attempt}.{ext}",
            safe_component(task_id),
            safe_component(tag)
        ));
        atomic_write(&p, bytes)?;
        Ok(p)
    }

    /// Absolute path of one artifact by bare file name, or `None` when the name tries to escape
    /// `artifacts/` (separators, `..`, drive letters) or the file does not exist.
    pub fn artifact_path(&self, project_id: &str, name: &str) -> Option<PathBuf> {
        if !safe_artifact_name(name) {
            return None;
        }
        let p = self.project_dir(project_id).join("artifacts").join(name);
        if p.is_file() {
            Some(p)
        } else {
            None
        }
    }

    /// P8.36: reads one binary artifact (mp4 / image / audio) by bare file name.
    pub fn read_artifact_bytes(&self, project_id: &str, name: &str) -> io::Result<Vec<u8>> {
        let p = self.artifact_path(project_id, name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("artifact not found: {name}"),
            )
        })?;
        fs::read(p)
    }

    pub fn write_summary(&self, project_id: &str, text: &str) -> io::Result<()> {
        let p = self.project_dir(project_id).join("summary.md");
        atomic_write(&p, text.as_bytes())
    }
}

fn append_jsonl<T: Serialize>(path: &Path, v: &T) -> io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let line = serde_json::to_string(v).map_err(invalid_data)?;
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{line}")?;
    Ok(())
}

/// Bare artifact file name guard (shared by `artifact_path` and the desktop artifact commands):
/// not empty, no path separator, no `..`, no `:` (drive letter / NTFS stream).
pub fn safe_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains(':')
}

/// Whitelisted binary artifact extensions; anything else becomes `bin`.
pub fn safe_artifact_ext(ext: &str) -> String {
    let e = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    match e.as_str() {
        "mp4" | "mov" | "webm" | "png" | "jpg" | "jpeg" | "m4a" | "mp3" | "wav" => e,
        _ => "bin".to_string(),
    }
}

/// File-name safe component for artifact names: keeps unicode alphanumerics plus `-` and `_`,
/// replaces everything else (including `/`, `\`, `.`, `:`, spaces — so `..` cannot escape the
/// `artifacts/` directory) with `_`. Empty input becomes `_`.
///
/// R7: two different raw ids can sanitise to the same string (`a/b` vs `a_b`), so whenever
/// anything was replaced the result gets a hash of the original appended
/// (`a_b-<16 hex>` = full 64-bit FNV-1a of the raw id). Clean ids keep their plain name
/// (`out` stays `out`), so existing artifact file names do not change.
fn safe_component(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if out.is_empty() {
        // R10: a bare `_` would collide with a literal `_` id; the hash keeps them apart
        format!("_{:016x}", fnv1a64(s.as_bytes()))
    } else if out == s {
        out
    } else {
        format!("{out}-{:016x}", fnv1a64(s.as_bytes()))
    }
}

fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<Vec<T>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        out.push(serde_json::from_str::<T>(l).map_err(invalid_data)?);
    }
    Ok(out)
}

/// Atomic write: temp file in the same directory, then rename over the target.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

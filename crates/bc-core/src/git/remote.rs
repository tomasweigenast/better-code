//! What leaves this computer: pushes and pull requests.

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use super::{Git, TIMEOUT, checked, run};

/// The user's hooks may run all their tests.
const PUSH_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// What a pull request says.
pub struct PullRequest<'a> {
    pub branch: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
}

impl Git {
    /// Where the user pushes a branch, or the ones like `like` if it is new.
    pub fn remote(&self, root: &Path, branch: &str, like: Option<&str>) -> Result<String> {
        let remotes = self.text(root, &["remote"])?;
        let remotes: Vec<_> = remotes.lines().collect();
        ensure!(!remotes.is_empty(), "the repository has no remote to push to");
        let set = |name: &str| self.setting(root, name);
        let mut names = vec![];
        for branch in [Some(branch), like].into_iter().flatten() {
            names.push(set(&format!("branch.{branch}.pushRemote"))?);
            names.push(set("remote.pushDefault")?);
            names.push(set(&format!("branch.{branch}.remote"))?);
        }
        names.push(Some("origin".into()));
        names.push((remotes.len() == 1).then(|| remotes[0].to_owned()));
        let known = names.into_iter().flatten().find(|name| remotes.contains(&name.as_str()));
        known.with_context(|| format!("to which remote? Set remote.pushDefault: {}", remotes.join(", ")))
    }

    fn setting(&self, root: &Path, name: &str) -> Result<Option<String>> {
        let mut command = self.command(root);
        command.args(["config", "--get", name]);
        let output = run(command, b"", TIMEOUT)?;
        let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((output.ok && !value.is_empty()).then_some(value))
    }

    /// The commit of a branch there, now.
    pub fn remote_tip(&self, root: &Path, remote: &str, branch: &str) -> Result<Option<String>> {
        let mut command = self.command(root);
        command.args(["ls-remote", "--", remote, &format!("refs/heads/{branch}")]);
        let output = checked(command, b"", TIMEOUT)?;
        let output = String::from_utf8_lossy(&output).into_owned();
        Ok(output.split_whitespace().next().map(str::to_owned))
    }

    /// Pushes a branch, unless it is there already. The user's hooks run.
    pub fn push(&self, root: &Path, remote: &str, branch: &str) -> Result<()> {
        let tip = self.tip(root, branch)?.with_context(|| format!("there is no branch {branch}"))?;
        if self.remote_tip(root, remote, branch)?.as_ref() == Some(&tip) {
            return Ok(());
        }
        let mut command = self.command(root);
        command.args(["push", "-q"]);
        if self.setting(root, &format!("branch.{branch}.merge"))?.is_none() {
            command.arg("--set-upstream");
        }
        command.args(["--", remote, &format!("refs/heads/{branch}:refs/heads/{branch}")]);
        checked(command, b"", PUSH_TIMEOUT).map(drop)
    }

    fn gh(&self, root: &Path) -> Command {
        let mut command = Command::new("gh");
        if !self.env.is_empty() {
            command.env_clear().envs(self.env.iter().map(|(name, value)| (name, value)));
        }
        command.env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1").current_dir(root);
        command
    }

    /// The address of the open pull request of a branch, if there is one.
    pub fn pull_request(&self, root: &Path, branch: &str, base: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Found {
            url: String,
        }
        let mut command = self.gh(root);
        command.args(["pr", "list", "--state", "open", "--json", "url", "--head", branch, "--base", base]);
        let found = checked(command, b"", TIMEOUT).context("looking for the pull request with gh")?;
        let found: Vec<Found> = serde_json::from_slice(&found).context("gh said something odd")?;
        Ok(found.into_iter().next().map(|found| found.url))
    }

    /// Opens a pull request, unless there is one, and returns its address.
    pub fn open_pull_request(&self, root: &Path, new: &PullRequest) -> Result<String> {
        if let Some(url) = self.pull_request(root, new.branch, new.base)? {
            return Ok(url);
        }
        let mut body = tempfile::NamedTempFile::new()?;
        body.write_all(new.body.as_bytes())?;
        let mut command = self.gh(root);
        command.args(["pr", "create", "--head", new.branch, "--base", new.base, "--title", new.title]);
        command.arg("--body-file").arg(body.path());
        let output = checked(command, b"", TIMEOUT).context("opening the pull request with gh")?;
        let output = String::from_utf8_lossy(&output).into_owned();
        // It prints the address in the last line.
        let url = output.lines().rev().map(str::trim).find(|line| line.starts_with("http"));
        url.map(str::to_owned).context("gh did not say the address of the pull request")
    }
}

#[cfg(all(test, unix))]
#[path = "remote_tests.rs"]
mod tests;

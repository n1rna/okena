//! The Claude Code skills okena ships: `okena` (the CLI reference for agents)
//! and `setup-okena` (the setup interview, run as `/setup-okena`).
//!
//! Both are embedded in every binary. The daemon writes them into the user's
//! skills folder on every start ([`ensure_installed`]), so an agent on its
//! machine — the orchestrator first — can use them with nothing to install;
//! `okena skill install` writes them by hand, for a project's folder too.

use std::io;
use std::path::{Path, PathBuf};

/// The CLI reference for agents.
pub const OKENA: &str = include_str!("agent_skills/okena.md");
/// The setup interview.
pub const SETUP_OKENA: &str = include_str!("agent_skills/setup-okena.md");

/// The skills, by the name each is installed and invoked under. The first is
/// what `okena skill show` prints without a name.
pub const SKILLS: &[(&str, &str)] = &[("okena", OKENA), ("setup-okena", SETUP_OKENA)];

/// The skills `name` selects: that one, or all of them without a name.
pub fn select(name: Option<&str>) -> Result<Vec<(&'static str, &'static str)>, String> {
    match name {
        None => Ok(SKILLS.to_vec()),
        Some(name) => SKILLS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|skill| vec![*skill])
            .ok_or_else(|| {
                let names: Vec<&str> = SKILLS.iter().map(|(n, _)| *n).collect();
                format!("No skill named `{name}`. Skills: {}.", names.join(", "))
            }),
    }
}

/// The user's Claude Code skills folder, `~/.claude/skills`.
pub fn user_skills_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".claude").join("skills"))
}

/// What [`write`] did with one skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Written {
    /// It was not there.
    Created,
    /// It was there with other text (an older okena's), and was replaced.
    Updated,
    /// It was there as this build has it.
    Unchanged,
}

/// Write `skills` under `root`, one `<name>/SKILL.md` each, leaving a file
/// that already says the same untouched. Returns each skill's path and what
/// was done; stops at the first error.
pub fn write(root: &Path, skills: &[(&str, &str)]) -> io::Result<Vec<(PathBuf, Written)>> {
    let mut out = Vec::new();
    for (name, content) in skills {
        let dir = root.join(name);
        let path = dir.join("SKILL.md");
        let done = match std::fs::read_to_string(&path) {
            Ok(existing) if existing == *content => Written::Unchanged,
            Ok(_) => Written::Updated,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Written::Created,
            Err(e) => return Err(e),
        };
        if done != Written::Unchanged {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&path, content)?;
        }
        out.push((path, done));
    }
    Ok(out)
}

/// Make sure every skill is in the user's skills folder as this build has
/// it: written when missing, replaced when it differs (a skill okena ships
/// follows okena's version). What the daemon runs on start.
pub fn ensure_installed() -> io::Result<Vec<(PathBuf, Written)>> {
    let root = user_skills_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home directory"))?;
    write(&root, SKILLS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_skill_names_itself_in_its_frontmatter() {
        for (name, content) in SKILLS {
            assert!(content.starts_with("---\n"), "{name}");
            assert!(content.contains(&format!("\nname: {name}\n")), "{name}");
            assert!(content.contains("\ndescription: "), "{name}");
        }
    }

    #[test]
    fn select_picks_one_or_all() {
        assert_eq!(select(None).unwrap().len(), SKILLS.len());
        assert_eq!(select(Some("setup-okena")).unwrap()[0].0, "setup-okena");
        assert!(select(Some("nope")).unwrap_err().contains("setup-okena"));
    }

    #[test]
    fn writing_creates_then_leaves_alone_then_updates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("skills");
        let first = write(&root, SKILLS).unwrap();
        assert!(first.iter().all(|(_, w)| *w == Written::Created));
        let path = root.join("setup-okena").join("SKILL.md");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SETUP_OKENA);

        let again = write(&root, SKILLS).unwrap();
        assert!(again.iter().all(|(_, w)| *w == Written::Unchanged));

        std::fs::write(&path, "an older okena's skill").unwrap();
        let after = write(&root, SKILLS).unwrap();
        assert_eq!(after[1], (path.clone(), Written::Updated));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SETUP_OKENA);
    }
}

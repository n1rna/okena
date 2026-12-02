//! One launcher entry per project, however many machines have a copy.
//!
//! The same repository is usually a project on this machine and on a remote
//! one (a devbox): `~/p/nance` here, `/data/repos/nance` there. A launcher
//! lists it once, and the machine the agent runs on is picked separately; an
//! entry then stands for that machine's copy.

/// A project a launcher can point an agent at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The client-side id (`remote:<connection>:<id>`).
    pub id: String,
    pub name: String,
    pub path: String,
    /// The connection the project lives on.
    pub host: String,
}

/// The copies of one project across machines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectGroup {
    pub key: String,
    /// The first copy's name.
    pub name: String,
    pub copies: Vec<Candidate>,
}

impl ProjectGroup {
    /// The copy on `host`, if that machine has one.
    pub fn on(&self, host: &str) -> Option<&Candidate> {
        self.copies.iter().find(|c| c.host == host)
    }

    /// The copy a launcher would use on `host`: that machine's, else the
    /// first. A copy from another machine then fails the start loudly ("on
    /// different machines") rather than dropping the project.
    pub fn resolve(&self, host: &str) -> &Candidate {
        self.on(host).unwrap_or(&self.copies[0])
    }

    pub fn hosts(&self) -> impl Iterator<Item = &str> {
        self.copies.iter().map(|c| c.host.as_str())
    }
}

/// The chip id an entry is picked by.
pub fn chip_id(key: &str) -> String {
    format!("group:{key}")
}

/// The key that chip id stands for.
pub fn key_of_chip(chip_id: &str) -> Option<&str> {
    chip_id.strip_prefix("group:")
}

/// What makes two projects the same one: the checkout's folder name, which a
/// clone keeps wherever it lands. The project's name only when the path has no
/// folder name to give.
pub fn group_key(name: &str, path: &str) -> String {
    let folder = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|f| !f.is_empty());
    folder.unwrap_or(name).to_lowercase()
}

/// Group `candidates` by [`group_key`], keeping their first-seen order. A
/// machine with two projects of one key keeps both: the first stays in the
/// group, the second gets an entry of its own.
pub fn group_projects(candidates: &[Candidate]) -> Vec<ProjectGroup> {
    let mut groups: Vec<ProjectGroup> = Vec::new();
    for candidate in candidates {
        let base = group_key(&candidate.name, &candidate.path);
        let mut key = base.clone();
        let mut n = 1;
        loop {
            match groups.iter_mut().find(|g| g.key == key) {
                Some(group) if group.on(&candidate.host).is_none() => {
                    group.copies.push(candidate.clone());
                    break;
                }
                Some(_) => {
                    n += 1;
                    key = format!("{base}#{n}");
                }
                None => {
                    groups.push(ProjectGroup {
                        key,
                        name: candidate.name.clone(),
                        copies: vec![candidate.clone()],
                    });
                    break;
                }
            }
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, name: &str, path: &str, host: &str) -> Candidate {
        Candidate {
            id: id.into(),
            name: name.into(),
            path: path.into(),
            host: host.into(),
        }
    }

    #[test]
    fn the_same_checkout_on_two_machines_is_one_entry() {
        let groups = group_projects(&[
            c("remote:local:a", "nance", "/Users/me/p/nance", "local"),
            c("remote:devbox:b", "nance", "/data/repos/nance", "devbox"),
            c("remote:local:c", "okena", "/Users/me/p/okena/", "local"),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].key, "nance");
        assert_eq!(groups[0].hosts().collect::<Vec<_>>(), ["local", "devbox"]);
        assert_eq!(groups[1].key, "okena");
    }

    #[test]
    fn an_entry_resolves_to_the_chosen_machines_copy() {
        let groups = group_projects(&[
            c("remote:local:a", "nance", "/Users/me/p/nance", "local"),
            c("remote:devbox:b", "nance", "/data/repos/nance", "devbox"),
            c("remote:local:c", "okena", "/Users/me/p/okena", "local"),
        ]);
        assert_eq!(groups[0].resolve("devbox").id, "remote:devbox:b");
        assert_eq!(groups[0].resolve("local").id, "remote:local:a");
        // Not on the devbox: the local copy, so the start is refused.
        assert!(groups[1].on("devbox").is_none());
        assert_eq!(groups[1].resolve("devbox").id, "remote:local:c");
    }

    #[test]
    fn two_projects_of_one_name_on_a_machine_stay_apart() {
        let groups = group_projects(&[
            c("a", "app", "/x/app", "local"),
            c("b", "app", "/y/app", "local"),
            c("d", "app", "/data/app", "devbox"),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].copies.len(), 2);
        assert_eq!(groups[1].key, "app#2");
    }

    #[test]
    fn a_chip_id_round_trips() {
        assert_eq!(key_of_chip(&chip_id("nance")), Some("nance"));
        assert_eq!(key_of_chip("remote:local:a"), None);
    }

    #[test]
    fn a_pathless_project_groups_by_name() {
        assert_eq!(group_key("Nance", ""), "nance");
        assert_eq!(group_key("x", "C:\\src\\Nance"), "nance");
    }
}

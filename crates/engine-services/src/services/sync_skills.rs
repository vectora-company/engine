//! Explicit bridge between portable sync resources and the scoped skill registry.
use super::{LocalSyncStore, ResourceKey, ResourceKind, ServicesError, SqliteSyncStore};
use crate::skill_store::{InstalledSkill, SkillOrigin, SqliteSkillStore};

fn key(name: &str) -> ResourceKey {
    ResourceKey {
        kind: ResourceKind::Skills,
        id: format!("skill-{}", blake3::hash(name.as_bytes()).to_hex()),
    }
}

impl SqliteSyncStore {
    /// Stage installed skills for synchronization. Existing staged changes are
    /// protected by compare-and-set. Deletions require explicit removal.
    pub fn stage_skills(
        &mut self,
        skills: &SqliteSkillStore,
        scope: &str,
    ) -> Result<usize, ServicesError> {
        let installed = skills.list(scope).map_err(|_| ServicesError::Invalid)?;
        let snapshot = self.snapshot()?;
        let mut count = 0;
        for entry in installed {
            let key = key(&entry.package.name);
            let bytes = serde_json::to_vec(&entry).map_err(|_| ServicesError::Invalid)?;
            let digest = super::reconciliation::hash(&bytes);
            if let Some(existing) = snapshot.get(&key) {
                if existing != &digest {
                    return Err(ServicesError::Invalid);
                }
                continue;
            }
            if !self.compare_and_set(&key, None, Some(&bytes))? {
                return Err(ServicesError::Transport);
            }
            count += 1;
        }
        Ok(count)
    }

    /// Activate all staged skills in one registry transaction. The host must
    /// explicitly trust `source` in the skill store. Remote provenance is not
    /// accepted as authority for local execution.
    pub fn activate_skills(
        &self,
        skills: &mut SqliteSkillStore,
        scope: &str,
        source: &str,
        consent: bool,
    ) -> Result<usize, ServicesError> {
        if !consent {
            return Err(ServicesError::Forbidden);
        }
        let mut entries = Vec::new();
        for key in self
            .snapshot()?
            .keys()
            .filter(|k| k.kind == ResourceKind::Skills)
        {
            let bytes = self.read(key)?.ok_or(ServicesError::Response)?;
            let entry: InstalledSkill =
                serde_json::from_slice(&bytes).map_err(|_| ServicesError::Response)?;
            entry
                .package
                .validate()
                .map_err(|_| ServicesError::Response)?;
            if self::key(&entry.package.name) != *key {
                return Err(ServicesError::Response);
            }
            entries.push(InstalledSkill {
                origin: SkillOrigin {
                    source: source.into(),
                    revision: entry.package.integrity.clone(),
                    signature: None,
                },
                package: entry.package,
            });
        }
        let count = entries.len();
        skills
            .install(scope, entries)
            .map_err(|_| ServicesError::Forbidden)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::{PackageKind, SKILL_CONTRACT_VERSION, SkillPackage};
    use std::path::Path;

    #[test]
    fn stages_validated_skills_and_requires_explicit_activation() {
        let mut skills = SqliteSkillStore::open(
            Path::new(":memory:"),
            ["local".to_owned(), "services-sync".to_owned()]
                .into_iter()
                .collect(),
        )
        .unwrap();
        let mut package = SkillPackage {
            contract_version: SKILL_CONTRACT_VERSION,
            name: "example".into(),
            description: None,
            version: "1.0.0".into(),
            kind: PackageKind::Skill,
            instructions: "Inspect the workspace".into(),
            dependencies: Default::default(),
            integrity: String::new(),
        };
        package.integrity = package.content_digest();
        skills
            .install(
                "scope",
                vec![InstalledSkill {
                    package,
                    origin: SkillOrigin {
                        source: "local".into(),
                        revision: "1".into(),
                        signature: None,
                    },
                }],
            )
            .unwrap();
        let mut sync = SqliteSyncStore::open(Path::new(":memory:"), "scope").unwrap();
        assert_eq!(sync.stage_skills(&skills, "scope").unwrap(), 1);
        assert_eq!(sync.stage_skills(&skills, "scope").unwrap(), 0);
        let mut target = SqliteSkillStore::open(
            Path::new(":memory:"),
            ["services-sync".to_owned()].into_iter().collect(),
        )
        .unwrap();
        assert!(
            sync.activate_skills(&mut target, "scope", "services-sync", false)
                .is_err()
        );
        assert_eq!(
            sync.activate_skills(&mut target, "scope", "services-sync", true)
                .unwrap(),
            1
        );
        assert_eq!(target.list("scope").unwrap().len(), 1);
    }
}

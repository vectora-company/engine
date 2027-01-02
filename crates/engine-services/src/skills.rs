//! Scoped skill and recipe packages supplied by a trusted host.
use engine_core::{Capability, ModuleDescriptor};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const SKILL_CONTRACT_VERSION: u16 = 1;

/// Descritor do módulo `skills` no registro da Engine.
///
/// `crate_name` é `engine-services`, a crate dona do módulo; a
/// fachada `vectora-engine` apenas reexporta.
/// Capacidade, operação concreta e teste de contrato:
/// - `skills.package-validation`: `SkillPackage::from_markdown, SkillPackage::validate`; teste `imports_markdown_with_dependencies_and_rejects_invalid_metadata`.
/// - `skills.scoped-registry`: `SkillRegistry::install, context`; teste `scoped_atomic_resolution_and_integrity`.
/// - `skills.dependency-validation`: `validate_installed_skills`; teste `validates_installed_dependencies_in_order`.
pub const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    name: "skills",
    crate_name: Some("engine-services"),
    capabilities: &[
        Capability::implemented("skills.package-validation", 1),
        Capability::implemented("skills.scoped-registry", 1),
        Capability::implemented("skills.dependency-validation", 1),
    ],
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    Skill,
    Recipe,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SkillPackage {
    pub contract_version: u16,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub version: String,
    pub kind: PackageKind,
    pub instructions: String,
    pub dependencies: BTreeMap<String, String>,
    pub integrity: String,
}

impl SkillPackage {
    /// Convert a SKILL.md document into a validated package. The caller must
    /// independently verify the source before installing it in a trusted store.
    pub fn from_markdown(document: &str, kind: PackageKind) -> Result<Self, SkillError> {
        #[derive(Deserialize)]
        struct Header {
            name: String,
            description: String,
            #[serde(default = "default_skill_version")]
            version: String,
            #[serde(default)]
            requires_skills: Option<Requirements>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Requirements {
            Map(BTreeMap<String, String>),
            List(Vec<Requirement>),
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Requirement {
            id: String,
            #[serde(alias = "constraint")]
            version: String,
        }
        if document.len() > 160 * 1024 {
            return Err(SkillError::Invalid);
        }
        let normalized = document.replace("\r\n", "\n");
        let (header, body) = normalized
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .ok_or(SkillError::Invalid)?;
        if header.len() > 16 * 1024 || body.trim().is_empty() {
            return Err(SkillError::Invalid);
        }
        let header: Header = serde_yaml_ng::from_str(header).map_err(|_| SkillError::Invalid)?;
        if header.description.trim().is_empty() {
            return Err(SkillError::Invalid);
        }
        let mut dependencies = BTreeMap::new();
        match header.requires_skills {
            None => {}
            Some(Requirements::Map(map)) => dependencies = map,
            Some(Requirements::List(list)) => {
                for requirement in list {
                    if dependencies
                        .insert(requirement.id, requirement.version)
                        .is_some()
                    {
                        return Err(SkillError::Invalid);
                    }
                }
            }
        }
        let mut package = Self {
            contract_version: SKILL_CONTRACT_VERSION,
            name: header.name,
            description: Some(header.description),
            version: header.version,
            kind,
            instructions: body.trim().into(),
            dependencies,
            integrity: String::new(),
        };
        package.integrity = package.content_digest();
        package.validate()?;
        Ok(package)
    }

    /// Hash all content except the integrity field itself.
    pub fn content_digest(&self) -> String {
        let mut content = self.clone();
        content.integrity.clear();
        let bytes = serde_json::to_vec(&content).expect("package contains only JSON values");
        blake3::hash(&bytes).to_hex().to_string()
    }

    pub fn validate(&self) -> Result<(), SkillError> {
        if self.contract_version != SKILL_CONTRACT_VERSION
            || self
                .description
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.len() > 4096)
            || !valid_name(&self.name)
            || self.instructions.trim().is_empty()
            || self.instructions.len() > 128 * 1024
            || !valid_metadata(&self.name, &self.version, &self.dependencies)
        {
            return Err(SkillError::Invalid);
        }
        if self.content_digest() != self.integrity {
            return Err(SkillError::Integrity);
        }
        Ok(())
    }
}

fn default_skill_version() -> String {
    "0.0.1".into()
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn valid_metadata(name: &str, version: &str, dependencies: &BTreeMap<String, String>) -> bool {
    valid_name(name)
        && version.len() <= 128
        && Version::parse(version).is_ok()
        && dependencies.len() <= 128
        && dependencies.iter().all(|(name, req)| {
            valid_name(name) && req.len() <= 256 && VersionReq::parse(req).is_ok()
        })
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SkillError {
    #[error("invalid package or scope")]
    Invalid,
    #[error("package integrity mismatch")]
    Integrity,
    #[error("missing dependency: {0}")]
    Missing(String),
    #[error("incompatible version: {0}")]
    Version(String),
    #[error("dependency cycle: {0}")]
    Cycle(String),
    #[error("package is required by another package: {0}")]
    InUse(String),
}

/// Serializable host-owned state. Restore through install to validate untrusted data.
#[derive(Default)]
pub struct SkillRegistry {
    scopes: BTreeMap<String, BTreeMap<String, SkillPackage>>,
}

impl SkillRegistry {
    pub fn install(&mut self, scope: &str, packages: Vec<SkillPackage>) -> Result<(), SkillError> {
        if scope.trim().is_empty() || scope.len() > 256 || scope.chars().any(char::is_control) {
            return Err(SkillError::Invalid);
        }
        if packages.len() > 256 {
            return Err(SkillError::Invalid);
        }
        let mut next = self.scopes.get(scope).cloned().unwrap_or_default();
        let mut names = BTreeSet::new();
        for package in packages {
            package.validate()?;
            if !names.insert(package.name.clone()) {
                return Err(SkillError::Invalid);
            }
            next.insert(package.name.clone(), package);
        }
        if next.len() > 256 {
            return Err(SkillError::Invalid);
        }
        for name in next.keys() {
            resolve(
                &next,
                name,
                &mut BTreeSet::new(),
                &mut BTreeSet::new(),
                &mut Vec::new(),
            )?;
        }
        self.scopes.insert(scope.into(), next);
        Ok(())
    }

    pub fn remove(&mut self, scope: &str, name: &str) -> Result<(), SkillError> {
        let packages = self
            .scopes
            .get_mut(scope)
            .ok_or_else(|| SkillError::Missing(name.into()))?;
        if packages
            .values()
            .any(|p| p.name != name && p.dependencies.contains_key(name))
        {
            return Err(SkillError::InUse(name.into()));
        }
        packages
            .remove(name)
            .ok_or_else(|| SkillError::Missing(name.into()))?;
        Ok(())
    }

    /// Export validated packages for persistence in the host's scoped storage.
    pub fn export(&self, scope: &str) -> Vec<SkillPackage> {
        self.scopes
            .get(scope)
            .map(|p| p.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Build a context layer from the selected packages and their dependencies.
    pub fn context_layer(
        &self,
        scope: &str,
        selected: &[String],
    ) -> Result<engine_harness::harness::ContextLayer, SkillError> {
        let skills = self
            .context(scope, selected)?
            .into_iter()
            .enumerate()
            .map(|(index, p)| {
                (
                    format!("{index:03}-{}@{}", p.name, p.version),
                    p.instructions,
                )
            })
            .collect();
        Ok(engine_harness::harness::ContextLayer {
            name: "installed-skills".into(),
            instructions: BTreeMap::new(),
            skills,
            configuration: BTreeMap::new(),
        })
    }

    /// Dependencies precede their consumers and are included only once.
    pub fn context(
        &self,
        scope: &str,
        selected: &[String],
    ) -> Result<Vec<SkillPackage>, SkillError> {
        if selected.len() > 256 {
            return Err(SkillError::Invalid);
        }
        let packages = self
            .scopes
            .get(scope)
            .ok_or_else(|| SkillError::Missing(scope.into()))?;
        let mut ordered = Vec::new();
        let mut visited = BTreeSet::new();
        for name in selected {
            resolve(
                packages,
                name,
                &mut BTreeSet::new(),
                &mut visited,
                &mut ordered,
            )?;
        }
        Ok(ordered)
    }
}

fn resolve(
    packages: &BTreeMap<String, SkillPackage>,
    name: &str,
    active: &mut BTreeSet<String>,
    visited: &mut BTreeSet<String>,
    ordered: &mut Vec<SkillPackage>,
) -> Result<(), SkillError> {
    if visited.contains(name) {
        return Ok(());
    }
    if !active.insert(name.into()) {
        return Err(SkillError::Cycle(name.into()));
    }
    let package = packages
        .get(name)
        .ok_or_else(|| SkillError::Missing(name.into()))?;
    for (dependency, requirement) in &package.dependencies {
        let dep = packages
            .get(dependency)
            .ok_or_else(|| SkillError::Missing(dependency.clone()))?;
        let version = Version::parse(&dep.version).map_err(|_| SkillError::Invalid)?;
        if !VersionReq::parse(requirement)
            .map_err(|_| SkillError::Invalid)?
            .matches(&version)
        {
            return Err(SkillError::Version(dependency.clone()));
        }
        resolve(packages, dependency, active, visited, ordered)?;
    }
    active.remove(name);
    visited.insert(name.into());
    ordered.push(package.clone());
    Ok(())
}

/// Validate an installed set with one version per skill and return dependency order.
pub fn validate_installed_skills(
    candidates: &BTreeMap<String, (String, BTreeMap<String, String>)>,
) -> Result<Vec<String>, SkillError> {
    if candidates.len() > 256 {
        return Err(SkillError::Invalid);
    }
    let mut packages = BTreeMap::new();
    for (name, (version, dependencies)) in candidates {
        if !valid_metadata(name, version, dependencies) {
            return Err(SkillError::Invalid);
        }
        packages.insert(
            name.clone(),
            SkillPackage {
                contract_version: SKILL_CONTRACT_VERSION,
                name: name.clone(),
                description: None,
                version: version.clone(),
                kind: PackageKind::Skill,
                instructions: String::new(),
                dependencies: dependencies.clone(),
                integrity: String::new(),
            },
        );
    }
    let mut order = Vec::new();
    let mut visited = BTreeSet::new();
    for name in packages.keys() {
        resolve(
            &packages,
            name,
            &mut BTreeSet::new(),
            &mut visited,
            &mut order,
        )?;
    }
    Ok(order.into_iter().map(|p| p.name).collect())
}

#[cfg(test)]
mod installed_tests {
    use super::*;
    #[test]
    fn metadata_limits_are_shared_by_packages_and_host_validation() {
        let mut p = super::tests::package("a", &[]);
        p.version = "1".repeat(129);
        p.integrity = p.content_digest();
        assert_eq!(p.validate(), Err(SkillError::Invalid));
        let candidates = [(p.name.clone(), (p.version.clone(), p.dependencies.clone()))].into();
        assert_eq!(
            validate_installed_skills(&candidates),
            Err(SkillError::Invalid)
        );

        let mut p = super::tests::package("a", &[]);
        p.dependencies
            .insert("b".into(), format!("{}1", " ".repeat(256)));
        p.integrity = p.content_digest();
        assert_eq!(p.validate(), Err(SkillError::Invalid));
        let candidates = [(p.name.clone(), (p.version.clone(), p.dependencies.clone()))].into();
        assert_eq!(
            validate_installed_skills(&candidates),
            Err(SkillError::Invalid)
        );
    }

    #[test]
    fn validates_installed_dependencies_in_order() {
        let mut candidates = BTreeMap::new();
        candidates.insert(
            "a".into(),
            ("1.0.0".into(), [("b".into(), "^1.0.0".into())].into()),
        );
        candidates.insert("b".into(), ("1.1.0".into(), BTreeMap::new()));
        assert_eq!(validate_installed_skills(&candidates).unwrap(), ["b", "a"]);
        candidates.get_mut("b").unwrap().0 = "2.0.0".into();
        assert!(matches!(
            validate_installed_skills(&candidates),
            Err(SkillError::Version(_))
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn package(name: &str, deps: &[(&str, &str)]) -> SkillPackage {
        let mut p = SkillPackage {
            contract_version: 1,
            name: name.into(),
            description: None,
            version: "1.0.0".into(),
            kind: PackageKind::Skill,
            instructions: "instructions".into(),
            dependencies: deps
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            integrity: String::new(),
        };
        p.integrity = p.content_digest();
        p
    }
    #[test]
    fn imports_markdown_with_dependencies_and_rejects_invalid_metadata() {
        let document = "---\nname: review\ndescription: Review code\nversion: '1.2.0'\nrequires_skills:\n  - id: base\n    constraint: '^1.0.0'\n---\nReview carefully.\n";
        let package = SkillPackage::from_markdown(document, PackageKind::Skill).unwrap();
        assert_eq!(package.name, "review");
        assert_eq!(package.description.as_deref(), Some("Review code"));
        let common = "---\nname: review\ndescription: Review code\nmetadata:\n  author: example\nallowed-tools: Read\n---\nReview carefully.\n";
        let imported = SkillPackage::from_markdown(common, PackageKind::Skill).unwrap();
        assert_eq!(imported.version, "0.0.1");
        assert_eq!(imported.description.as_deref(), Some("Review code"));
        assert_eq!(package.dependencies.get("base").unwrap(), "^1.0.0");
        assert_eq!(package.instructions, "Review carefully.");
        package.validate().unwrap();
        assert!(
            SkillPackage::from_markdown(&document.replace("1.2.0", "invalid"), PackageKind::Skill)
                .is_err()
        );
        assert!(
            SkillPackage::from_markdown(
                &document.replace("description: Review code", "description: ''"),
                PackageKind::Skill
            )
            .is_err()
        );
        assert!(
            SkillPackage::from_markdown(
                &document.replace("name: review", "name: review\nname: other"),
                PackageKind::Skill
            )
            .is_err()
        );
        assert!(
            SkillPackage::from_markdown(
                &document.replace("id: base", "id: base\n  - id: base\n    version: '^1.0.0'"),
                PackageKind::Skill
            )
            .is_err()
        );
        assert!(SkillPackage::from_markdown("No frontmatter", PackageKind::Skill).is_err());
    }

    #[test]
    fn scoped_atomic_resolution_and_integrity() {
        let mut registry = SkillRegistry::default();
        let a = package("a", &[("b", "^1")]);
        let b = package("b", &[]);
        assert!(matches!(
            registry.install("one", vec![a.clone()]),
            Err(SkillError::Missing(_))
        ));
        registry.install("one", vec![a, b]).unwrap();
        let result = registry.context("one", &["a".into()]).unwrap();
        assert_eq!(
            result.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(registry.context("two", &["a".into()]).is_err());
        assert!(matches!(
            registry.remove("one", "b"),
            Err(SkillError::InUse(_))
        ));
        let mut corrupt = package("c", &[]);
        corrupt.instructions.push('!');
        assert_eq!(
            registry.install("one", vec![corrupt]),
            Err(SkillError::Integrity)
        );
        assert!(matches!(
            registry.install(
                "two",
                vec![package("a", &[("b", "*")]), package("b", &[("a", "*")])]
            ),
            Err(SkillError::Cycle(_))
        ));
        assert!(matches!(
            registry.install("two", vec![package("a", &[("b", "^2")]), package("b", &[])]),
            Err(SkillError::Version(_))
        ));
    }
}

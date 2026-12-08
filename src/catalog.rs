use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

type Mappings = BTreeMap<String, String>;

pub(crate) struct Catalog {
    default: String,
    path: Option<PathBuf>,
    entries: Mappings,
}

fn load(path: &Path) -> io::Result<Mappings> {
    match File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(file)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Mappings::new()),
        Err(e) => Err(e),
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:/@".contains(&b))
}

impl Catalog {
    pub(crate) fn new(default: String, path: Option<PathBuf>) -> io::Result<Self> {
        let mut entries = path.as_deref().map(load).transpose()?.unwrap_or_default();
        entries.insert(default.clone(), default.clone());
        Ok(Self {
            default,
            path,
            entries,
        })
    }

    pub(crate) fn entries(&self) -> &Mappings {
        &self.entries
    }

    pub(crate) fn set(&mut self, alias: &str, target: &str) -> io::Result<()> {
        if !valid_id(alias) || !valid_id(target) || alias == self.default && alias != target {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "模型 ID 无效，或尝试修改默认模型的映射",
            ));
        }
        if let Some(path) = &self.path {
            let parent = path
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(parent)?;
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path.with_added_extension("lock"))?;
            lock.lock()?;
            let mut entries = load(path)?;
            entries.insert(alias.into(), target.into());
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer_pretty(&mut tmp, &entries)?;
            tmp.flush()?;
            tmp.as_file().sync_all()?;
            tmp.persist(path)?;
            entries.insert(self.default.clone(), self.default.clone());
            self.entries = entries;
        } else {
            self.entries.insert(alias.into(), target.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_mappings_across_restarts_and_other_writers() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("models.json"));
        let mut first = Catalog::new("default".into(), path.clone()).unwrap();
        let mut second = Catalog::new("default".into(), path.clone()).unwrap();
        first.set("fast", "upstream-a").unwrap();
        second.set("large", "upstream-b").unwrap();
        second.set("fast", "upstream-c").unwrap();
        let restored = Catalog::new("default".into(), path).unwrap();
        assert_eq!(restored.entries()["fast"], "upstream-c");
        assert_eq!(restored.entries()["large"], "upstream-b");
        assert_eq!(restored.entries()["default"], "default");
    }
}

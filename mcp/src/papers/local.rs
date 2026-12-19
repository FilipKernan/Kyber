//! One `<id>.json` per paper in a folder. Writes are atomic (temp file + rename).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::{
    Citation, Paper, PaperStore, check_id, citing, merge_citations, newest, normalize_tags, now, paper_id_for, rank,
};

pub struct LocalStore {
    root: PathBuf,
}

impl LocalStore {
    pub fn open(root: impl AsRef<Path>) -> Result<LocalStore> {
        let root = root.as_ref().to_path_buf();
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(LocalStore { root })
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        check_id(id)?;
        Ok(self.root.join(format!("{id}.json")))
    }

    /// Every readable paper, in file-name order. Files that don't parse are skipped.
    fn all(&self) -> Result<Vec<Paper>> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.root)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        Ok(files
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect())
    }

    fn write(&self, paper: &Paper) -> Result<()> {
        let path = self.path(&paper.id)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(paper)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }
}

impl PaperStore for LocalStore {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<Paper>> {
        Ok(rank(self.all()?, query, limit))
    }

    fn get(&self, id: &str) -> Result<Option<Paper>> {
        let path = self.path(id)?;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&std::fs::read_to_string(&path)?)?))
    }

    fn recent(&self, limit: usize) -> Result<Vec<Paper>> {
        Ok(newest(self.all()?, limit))
    }

    fn add(&self, mut paper: Paper) -> Result<(Paper, bool)> {
        if paper.id.is_empty() {
            paper.id = paper_id_for(&paper.title, &paper.url);
        }
        if let Some(existing) = self.get(&paper.id)? {
            return Ok((existing, false));
        }
        if paper.added_at.is_empty() {
            paper.added_at = now();
        }
        paper.tags = normalize_tags(&paper.tags);
        paper.cites = merge_citations(&paper.id, &[], &paper.cites);
        self.write(&paper)?;
        Ok((paper, true))
    }

    fn tag(&self, id: &str, tags: &[String]) -> Result<Option<Paper>> {
        let Some(mut paper) = self.get(id)? else {
            return Ok(None);
        };
        let mut all = paper.tags.clone();
        all.extend(normalize_tags(tags));
        all.sort();
        all.dedup();
        paper.tags = all;
        self.write(&paper)?;
        Ok(Some(paper))
    }

    fn add_citations(&self, id: &str, cites: &[Citation]) -> Result<Option<Paper>> {
        let Some(mut paper) = self.get(id)? else {
            return Ok(None);
        };
        paper.cites = merge_citations(&paper.id, &paper.cites, cites);
        self.write(&paper)?;
        Ok(Some(paper))
    }

    fn cited_by(&self, id: &str) -> Result<Vec<Paper>> {
        Ok(citing(self.all()?, id))
    }
}

//! Likeness of a face to a reference set, with the set's own leave-one-out baseline.
//!
//! A likeness number alone says little: embedders differ, and a person's own photos are not
//! all alike. So every comparison is read against the reference set itself: for each
//! reference photo, its mean cosine to the other reference photos. A picture that sits inside
//! that spread looks as much like the set as the set looks like itself. These numbers rank and
//! flag; they do not decide who someone is.

use serde::{Deserialize, Serialize};

/// Cosine of two vectors of the same length; `None` for different lengths or a zero vector.
pub fn cosine(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let (mut dot, mut na, mut nb) = (0f64, 0f64, 0f64);
    for (x, y) in a.iter().zip(b) {
        dot += *x as f64 * *y as f64;
        na += *x as f64 * *x as f64;
        nb += *y as f64 * *y as f64;
    }
    (na > 0.0 && nb > 0.0).then(|| (dot / (na.sqrt() * nb.sqrt())) as f32)
}

/// One reference photo's embedding, with the id the host knows it by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub id: String,
    pub embedding: Vec<f32>,
}

/// How alike the reference photos are to each other (leave one out).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Baseline {
    pub count: usize,
    /// Mean over references of each one's mean cosine to the others.
    pub mean: f32,
    /// The least typical reference's mean cosine to the others.
    pub min: f32,
    pub max: f32,
    /// Each reference's own leave-one-out mean, in the order given.
    pub per_reference: Vec<(String, f32)>,
}

/// One picture against the set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Likeness {
    /// Mean cosine to every reference photo.
    pub mean: f32,
    /// The closest reference photo and its cosine.
    pub best: f32,
    pub best_id: String,
    /// `mean - baseline.mean`: 0 is "as alike as the set is to itself", negative is less alike.
    pub against_baseline: f32,
    /// "inside" (at or above the least typical reference), "below" (under every reference's own
    /// mean) or "no-baseline" (fewer than two references).
    pub reading: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReferenceSet {
    references: Vec<Reference>,
    baseline: Option<Baseline>,
}

impl ReferenceSet {
    /// A set of one or more embeddings of the same length. The baseline needs two or more.
    pub fn new(references: Vec<Reference>) -> Result<ReferenceSet, String> {
        let first = references.first().ok_or("a reference set needs at least one picture")?;
        let length = first.embedding.len();
        if let Some(odd) = references.iter().find(|r| r.embedding.len() != length || r.embedding.is_empty()) {
            return Err(format!("reference {} has {} numbers, not {length}: they were made by different engines", odd.id, odd.embedding.len()));
        }
        let baseline = (references.len() >= 2).then(|| {
            let per_reference: Vec<(String, f32)> = references.iter().enumerate().map(|(i, r)| {
                let others: Vec<f32> = references.iter().enumerate().filter(|(j, _)| *j != i).filter_map(|(_, o)| cosine(&r.embedding, &o.embedding)).collect();
                (r.id.clone(), others.iter().sum::<f32>() / others.len().max(1) as f32)
            }).collect();
            let values: Vec<f32> = per_reference.iter().map(|(_, v)| *v).collect();
            Baseline {
                count: references.len(),
                mean: values.iter().sum::<f32>() / values.len() as f32,
                min: values.iter().copied().fold(f32::INFINITY, f32::min),
                max: values.iter().copied().fold(f32::NEG_INFINITY, f32::max),
                per_reference,
            }
        });
        Ok(ReferenceSet { references, baseline })
    }

    pub fn baseline(&self) -> Option<&Baseline> {
        self.baseline.as_ref()
    }

    pub fn len(&self) -> usize {
        self.references.len()
    }

    pub fn is_empty(&self) -> bool {
        self.references.is_empty()
    }

    /// One embedding against the set. A picture that is itself in the set is compared with the
    /// others only (leave one out), so a reference photo does not score against itself.
    pub fn compare(&self, embedding: &[f32], own_id: Option<&str>) -> Result<Likeness, String> {
        let scored: Vec<(&str, f32)> = self.references.iter()
            .filter(|r| own_id != Some(r.id.as_str()))
            .map(|r| cosine(embedding, &r.embedding).map(|c| (r.id.as_str(), c)).ok_or_else(|| format!("the picture's embedding does not match reference {} (different engine?)", r.id)))
            .collect::<Result<_, _>>()?;
        let (best_id, best) = scored.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).ok_or("no other reference to compare with")?;
        let mean = scored.iter().map(|(_, c)| c).sum::<f32>() / scored.len() as f32;
        let (against_baseline, reading) = match &self.baseline {
            Some(baseline) => (mean - baseline.mean, if mean >= baseline.min { "inside" } else { "below" }.to_string()),
            None => (0.0, "no-baseline".to_string()),
        };
        Ok(Likeness { mean, best, best_id: best_id.to_string(), against_baseline, reading })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, v: &[f32]) -> Reference {
        Reference { id: id.into(), embedding: v.to_vec() }
    }

    #[test]
    fn cosine_of_known_vectors() {
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), Some(1.0));
        assert!(cosine(&[1.0, 0.0], &[0.0, 2.0]).unwrap().abs() < 1e-7);
        assert_eq!(cosine(&[1.0], &[1.0, 2.0]), None);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), None);
    }

    #[test]
    fn the_baseline_is_leave_one_out_and_a_member_is_not_compared_with_itself() {
        let set = ReferenceSet::new(vec![r("a", &[1.0, 0.0]), r("b", &[1.0, 0.1]), r("c", &[0.0, 1.0])]).unwrap();
        let baseline = set.baseline().unwrap();
        assert_eq!(baseline.count, 3);
        assert!(baseline.min < baseline.mean && baseline.mean < baseline.max);
        let own = set.compare(&[1.0, 0.0], Some("a")).unwrap();
        assert!(own.best < 1.0, "a must not match itself: {own:?}");
        let outsider = set.compare(&[-1.0, -1.0], None).unwrap();
        assert_eq!(outsider.reading, "below");
        assert!(outsider.against_baseline < 0.0);
    }

    #[test]
    fn mixed_engines_and_empty_sets_are_refused() {
        assert!(ReferenceSet::new(vec![]).is_err());
        assert!(ReferenceSet::new(vec![r("a", &[1.0, 0.0]), r("b", &[1.0, 0.0, 0.0])]).unwrap_err().contains("different engines"));
        let one = ReferenceSet::new(vec![r("a", &[1.0, 0.0])]).unwrap();
        assert!(one.baseline().is_none());
        assert_eq!(one.compare(&[1.0, 0.0], None).unwrap().reading, "no-baseline");
        assert!(one.compare(&[1.0, 0.0, 0.0], None).is_err());
    }
}

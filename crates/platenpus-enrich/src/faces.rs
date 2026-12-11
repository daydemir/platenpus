use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use platenpus_contracts::{
    AssertedBy, AssertionKey, AssertionRecord, AssertionState, AssertionSubject, AssertionValue,
    CoordinateSpace, Evidence, EvidenceSide, FieldName, LogicalItemId, NonBlankText, PersonId,
    ProducerVersion, Provenance, RecordId, RectF64, UnitInterval,
};
use platenpus_core::hash_bytes;
use serde::{Deserialize, Serialize};

use crate::EnrichError;
use crate::assertions::{Archive, AssertionProposal, commit};
use crate::models::{LocalModelSpec, ModelRole, validate_model_spec};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceDetection {
    pub subject_key: RecordId,
    pub logical_item_id: LogicalItemId,
    pub capture_id: RecordId,
    pub box_px: RectF64,
    pub coordinate_space: CoordinateSpace,
    pub embedding: Vec<f32>,
}

impl FaceDetection {
    fn subject(&self) -> AssertionSubject {
        AssertionSubject::FaceRegion {
            subject_key: self.subject_key.clone(),
        }
    }

    fn key(&self) -> AssertionKey {
        AssertionKey::new(
            &self.logical_item_id,
            FieldName::PersonIdentity,
            &self.subject(),
        )
    }

    fn evidence(&self) -> Evidence {
        Evidence {
            side: EvidenceSide::Front,
            capture_id: self.capture_id.clone(),
            literal_transcription: None,
            region_px: Some(self.box_px),
            coordinate_space: self.coordinate_space,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClusterOptions {
    pub min_similarity: UnitInterval,
    pub ambiguity_band: UnitInterval,
}

impl Default for ClusterOptions {
    fn default() -> Self {
        Self {
            min_similarity: UnitInterval::ratio::<72, 100>(),
            ambiguity_band: UnitInterval::ratio::<5, 100>(),
        }
    }
}

fn normalize(face: &FaceDetection, dimension: usize) -> Result<Vec<f64>, EnrichError> {
    let embedding: Vec<_> = face.embedding.iter().copied().map(f64::from).collect();
    let norm = embedding
        .iter()
        .map(|value| value * value)
        .sum::<f64>()
        .sqrt();
    if embedding.len() != dimension || !norm.is_finite() || norm == 0.0 {
        return Err(EnrichError::InvalidEmbedding(face.subject_key.clone()));
    }
    Ok(embedding.into_iter().map(|value| value / norm).collect())
}

fn cosine(left: &[f64], right: &[f64]) -> f64 {
    left.iter()
        .zip(right)
        .map(|(a, b)| a * b)
        .sum::<f64>()
        .clamp(-1.0, 1.0)
}

struct Face<'a> {
    detection: &'a FaceDetection,
    normalized: Vec<f64>,
    head: Option<&'a AssertionRecord>,
}

impl Face<'_> {
    fn anchor(&self) -> Option<Anchor<'_>> {
        let head = self
            .head
            .filter(|head| head.state == AssertionState::Confirmed)?;
        let AssertionValue::Person {
            local_person_id,
            display_name,
            box_px,
            coordinate_space,
        } = &head.value
        else {
            return None;
        };
        if self.detection.box_px != *box_px
            || self.detection.coordinate_space != *coordinate_space
            || head
                .evidence
                .as_ref()
                .is_some_and(|evidence| evidence.capture_id != self.detection.capture_id)
        {
            return None;
        }
        Some(Anchor {
            person_id: local_person_id,
            name: display_name,
            assertion_id: &head.id,
            normalized: &self.normalized,
        })
    }

    fn is_reviewable(&self) -> bool {
        self.head
            .is_none_or(|head| head.state == AssertionState::Suggested)
    }
}

struct Anchor<'a> {
    person_id: &'a PersonId,
    name: &'a NonBlankText,
    assertion_id: &'a RecordId,
    normalized: &'a [f64],
}

#[derive(Clone, Copy)]
struct Candidate<'a> {
    anchor: &'a Anchor<'a>,
    similarity: f64,
}

enum Match<'a> {
    Unmatched,
    Identified(Candidate<'a>),
    Ambiguous(Vec<RecordId>),
}

fn match_anchors<'a>(
    face: &Face<'_>,
    anchors: &'a [Anchor<'a>],
    options: ClusterOptions,
) -> Match<'a> {
    let threshold = options.min_similarity.get();
    let band = options.ambiguity_band.get();
    let mut candidates: Vec<_> = anchors
        .iter()
        .map(|anchor| Candidate {
            anchor,
            similarity: cosine(&face.normalized, anchor.normalized),
        })
        .filter(|candidate| candidate.similarity >= threshold - band)
        .collect();
    candidates.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));
    let Some(&best) = candidates.first() else {
        return Match::Unmatched;
    };
    let distinct_people = candidates.iter().filter(|candidate| {
        candidate.similarity >= threshold || best.similarity - candidate.similarity <= band
    });
    let alternatives = distinct_people
        .clone()
        .any(|candidate| candidate.anchor.person_id != best.anchor.person_id);
    if alternatives || best.similarity < threshold {
        let conflicts = distinct_people
            .map(|candidate| candidate.anchor.assertion_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        return Match::Ambiguous(conflicts);
    }
    Match::Identified(best)
}

fn complete_link(faces: &[&Face<'_>], threshold: f64) -> Vec<Vec<usize>> {
    let mut clusters: Vec<_> = (0..faces.len()).map(|i| vec![i]).collect();
    let mut similarities: Vec<Vec<f64>> = faces
        .iter()
        .map(|left| {
            faces
                .iter()
                .map(|right| cosine(&left.normalized, &right.normalized))
                .collect()
        })
        .collect();
    loop {
        let best = clusters
            .iter()
            .enumerate()
            .flat_map(|(i, left)| {
                clusters
                    .iter()
                    .enumerate()
                    .skip(i + 1)
                    .map(move |(j, right)| (i, j, left[0], right[0]))
            })
            .map(|(i, j, left, right)| (i, j, similarities[left][right]))
            .filter(|(_, _, similarity)| *similarity >= threshold)
            .reduce(|best, candidate| {
                if candidate.2 > best.2 {
                    candidate
                } else {
                    best
                }
            });
        let Some((i, j, _)) = best else {
            return clusters;
        };
        let merged = clusters.remove(j);
        let left = clusters[i][0];
        let right = merged[0];
        for cluster in &clusters {
            let other = cluster[0];
            let minimum = similarities[left][other].min(similarities[right][other]);
            similarities[left][other] = minimum;
            similarities[other][left] = minimum;
        }
        clusters[i].extend(merged);
    }
}

struct Assignment {
    person_id: PersonId,
    name: NonBlankText,
    confidence: UnitInterval,
    conflicts: Vec<RecordId>,
}

impl Assignment {
    fn provisional(first: &Face<'_>, reserved: &BTreeSet<&PersonId>) -> Result<Self, EnrichError> {
        let digest = hash_bytes(&serde_json::to_vec(&first.detection.key())?);
        let mut person_id = PersonId::new(format!("cluster_{}", digest.hex()))?;
        while reserved.contains(&person_id) {
            person_id = PersonId::new(format!("{person_id}_new"))?;
        }
        Ok(Self {
            person_id,
            name: NonBlankText::new("Unidentified person")?,
            confidence: UnitInterval::ratio::<0, 1>(),
            conflicts: Vec::new(),
        })
    }

    fn proposal(
        &self,
        face: &FaceDetection,
        model: &LocalModelSpec,
        producer: &ProducerVersion,
    ) -> AssertionProposal {
        AssertionProposal {
            producer_version: producer.clone(),
            logical_item_id: face.logical_item_id.clone(),
            subject: face.subject(),
            field_name: FieldName::PersonIdentity,
            value: AssertionValue::Person {
                local_person_id: self.person_id.clone(),
                display_name: self.name.clone(),
                box_px: face.box_px,
                coordinate_space: face.coordinate_space,
            },
            evidence: Some(face.evidence()),
            provenance: Provenance {
                asserted_by: AssertedBy::FaceCluster,
                model_id: Some(model.id.clone()),
                confidence: self.confidence,
            },
            state: AssertionState::Suggested,
            conflicts_with_assertion_ids: self.conflicts.clone(),
        }
    }
}

fn cluster_proposals(
    faces: &[Face<'_>],
    model: &LocalModelSpec,
    options: ClusterOptions,
    reserved: &BTreeSet<&PersonId>,
    producer: &ProducerVersion,
) -> Result<Vec<AssertionProposal>, EnrichError> {
    let anchors: Vec<_> = faces.iter().filter_map(Face::anchor).collect();
    let mut unmatched = Vec::new();
    let mut proposals = Vec::new();
    for face in faces.iter().filter(|face| face.is_reviewable()) {
        let assignment = match match_anchors(face, &anchors, options) {
            Match::Unmatched => {
                unmatched.push(face);
                continue;
            }
            Match::Identified(candidate) => Assignment {
                person_id: candidate.anchor.person_id.clone(),
                name: candidate.anchor.name.clone(),
                confidence: UnitInterval::new(candidate.similarity)?,
                conflicts: Vec::new(),
            },
            Match::Ambiguous(conflicts) => Assignment {
                conflicts,
                ..Assignment::provisional(face, reserved)?
            },
        };
        proposals.push(assignment.proposal(face.detection, model, producer));
    }
    for cluster in complete_link(&unmatched, options.min_similarity.get()) {
        let Some(first) = cluster.first() else {
            continue;
        };
        let mut assignment = Assignment::provisional(unmatched[*first], reserved)?;
        for &i in &cluster {
            let face = unmatched[i];
            let confidence = cluster
                .iter()
                .copied()
                .filter(|&j| j != i)
                .map(|j| cosine(&face.normalized, &unmatched[j].normalized))
                .reduce(f64::min)
                .unwrap_or(0.0);
            assignment.confidence = UnitInterval::new(confidence)?;
            proposals.push(assignment.proposal(face.detection, model, producer));
        }
    }
    Ok(proposals)
}

pub fn cluster_faces(
    root: &Path,
    detections: &[FaceDetection],
    model: &LocalModelSpec,
    options: ClusterOptions,
    producer: ProducerVersion,
) -> Result<Vec<AssertionRecord>, EnrichError> {
    validate_model_spec(model)?;
    if model.role != ModelRole::FaceEmbedder {
        return Err(EnrichError::ModelMismatch(model.id.clone()));
    }
    let archive = Archive::open(root)?;
    let mut ordered = BTreeMap::new();
    let dimension = detections.first().map_or(0, |face| face.embedding.len());
    for detection in detections {
        let normalized = normalize(detection, dimension)?;
        archive.require_item(&detection.logical_item_id)?;
        archive.require_capture(&detection.evidence())?;
        if let Some(geometry) = archive.geometry.get(&detection.logical_item_id)
            && !geometry
                .front_region
                .as_ref()
                .is_some_and(|front| front.capture.capture_id == detection.capture_id)
        {
            return Err(EnrichError::InvalidEvidenceCapture(
                detection.capture_id.clone(),
            ));
        }
        let key = detection.key();
        let head = archive.heads.get(&key);
        if ordered
            .insert(
                key,
                Face {
                    detection,
                    normalized,
                    head,
                },
            )
            .is_some()
        {
            return Err(EnrichError::DuplicateFace(detection.subject_key.clone()));
        }
    }
    let faces: Vec<_> = ordered.into_values().collect();
    let reserved = archive
        .heads
        .values()
        .filter(|head| head.state == AssertionState::Confirmed)
        .filter_map(|head| match &head.value {
            AssertionValue::Person {
                local_person_id, ..
            } => Some(local_person_id),
            _ => None,
        })
        .collect();
    let assertions = cluster_proposals(&faces, model, options, &reserved, &producer)?
        .into_iter()
        .map(|proposal| archive.prepare(proposal))
        .collect::<Result<Vec<_>, _>>()?;
    commit(root, assertions)
}

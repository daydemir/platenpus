use std::collections::BTreeMap;
use std::path::Path;

use platenpus_contracts::{
    AssertedBy, AssertionKey, AssertionRecord, AssertionState, AssertionSubject, AssertionValue,
    ContractError, CoordinateSpace, EdtfDate, EdtfPrecision, Evidence, EvidenceSide, FieldName,
    LiteralText, LogicalItemId, NonBlankText, ProducerVersion, Provenance, RecordId, RectF64,
    UnitInterval,
};
use serde::Deserialize;

use crate::EnrichError;
use crate::assertions::{Archive, AssertionProposal, can_refresh, commit, retract_suggestion};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterpretedDate {
    pub edtf: EdtfDate,
    pub human_label: NonBlankText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(
    feature = "cli",
    derive(clap::ValueEnum),
    value(rename_all = "snake_case")
)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionKind {
    Caption,
    BackAddress,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackTranscription {
    pub logical_item_id: LogicalItemId,
    pub back_capture_id: RecordId,
    pub text: LiteralText,
    pub region_px: Option<RectF64>,
    pub coordinate_space: CoordinateSpace,
    pub kind: TranscriptionKind,
    pub confidence: UnitInterval,
}

fn month_or_season(word: &str) -> Option<u8> {
    match word.trim_end_matches('.').to_ascii_lowercase().as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "sept" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        "spring" => Some(21),
        "summer" => Some(22),
        "fall" | "autumn" => Some(23),
        "winter" => Some(24),
        _ => None,
    }
}

fn canonical(text: &str, lab_stamp: bool) -> Result<EdtfDate, ContractError> {
    if let Ok(date) = EdtfDate::parse(text) {
        return Ok(date);
    }
    if let Some((start, end)) = text.split_once("..")
        && !start.trim().is_empty()
        && !end.trim().is_empty()
    {
        return EdtfDate::parse(format!("{}/{}", start.trim(), end.trim()));
    }
    let lower = text.to_ascii_lowercase();
    let (text, circa) = match lower.split_once(' ') {
        Some(("c." | "ca." | "circa", date)) => (date.trim_start(), true),
        _ => (lower.as_str(), false),
    };
    let (body, qualifier) = match text.as_bytes().last() {
        Some(b'?') => (&text[..text.len() - 1], if circa { "%" } else { "?" }),
        Some(b'%') => (&text[..text.len() - 1], "%"),
        Some(b'~') => (&text[..text.len() - 1], "~"),
        _ => (text, if circa { "~" } else { "" }),
    };
    if let Some(decade) = body.strip_suffix("0's").or_else(|| body.strip_suffix("0s")) {
        return EdtfDate::parse(format!("{decade}X{qualifier}"));
    }
    let words = body.split_whitespace().collect::<Vec<_>>();
    let year_prefix = |year: &str| {
        if lab_stamp && year.len() == 2 && year.parse::<u8>().is_ok_and(|y| y >= 50) {
            "19"
        } else {
            ""
        }
    };
    match words.as_slice() {
        [word, year] if let Some(code) = month_or_season(word) => {
            return EdtfDate::parse(format!("{}{year}-{code:02}{qualifier}", year_prefix(year)));
        }
        [first, second, year] => {
            let (month, day) = if month_or_season(first).is_some() {
                (first, second)
            } else {
                (second, first)
            };
            if let Some(month @ 1..=12) = month_or_season(month)
                && let Ok(day) = day.trim_end_matches(',').parse::<u8>()
            {
                return EdtfDate::parse(format!(
                    "{}{year}-{month:02}-{day:02}{qualifier}",
                    year_prefix(year)
                ));
            }
        }
        _ => {}
    }
    EdtfDate::parse(format!("{body}{qualifier}"))
}

fn interpret(text: &str, lab_stamp: bool) -> Result<InterpretedDate, EnrichError> {
    let label = text.split_whitespace().collect::<Vec<_>>().join(" ");
    Ok(InterpretedDate {
        edtf: canonical(&label, lab_stamp)?,
        human_label: NonBlankText::new(label)?,
    })
}

pub fn parse_fuzzy_date(text: &str) -> Result<InterpretedDate, EnrichError> {
    interpret(text, false)
}

fn token(word: &str) -> &str {
    word.trim_matches([',', ';', ':', '(', ')', '[', ']', '"'])
}

fn collect_dates(words: &[&str], lab_stamp: bool, dates: &mut BTreeMap<EdtfDate, NonBlankText>) {
    let mut start = 0;
    while start < words.len() {
        let span = (start + 1..=words.len().min(start + 4))
            .rev()
            .find_map(|end| {
                let label = words[start..end].join(" ");
                let date = interpret(&label, lab_stamp).ok()?;
                if date.edtf.precision() == EdtfPrecision::Year {
                    let year = date.edtf.as_str().get(..4)?.parse::<u16>().ok()?;
                    if !(1826..=2100).contains(&year) {
                        return None;
                    }
                }
                Some((end, date))
            });
        match span {
            Some((end, date)) => {
                dates.entry(date.edtf).or_insert(date.human_label);
                start = end;
            }
            None => start += 1,
        }
    }
}

fn date_fields(text: &str) -> impl Iterator<Item = (FieldName, AssertionValue)> {
    let mut exposure = BTreeMap::new();
    let mut processed = BTreeMap::new();
    for line in text.lines() {
        let words: Vec<_> = line.split_whitespace().map(token).collect();
        let stamp = words.iter().enumerate().find_map(|(i, word)| {
            let marker = word.to_ascii_lowercase();
            let brand = matches!(marker.as_str(), "kodak" | "fuji" | "fujifilm");
            let explicit = matches!(marker.as_str(), "processed" | "processing")
                || (brand
                    && words.get(i + 1).is_some_and(|word| {
                        matches!(
                            word.to_ascii_lowercase().as_str(),
                            "lab" | "processed" | "processing"
                        )
                    }));
            (brand || explicit).then_some((i, explicit))
        });
        if let Some((i, explicit)) = stamp {
            let mut lab_dates = BTreeMap::new();
            collect_dates(&words[i + 1..], true, &mut lab_dates);
            if lab_dates.is_empty() && explicit {
                collect_dates(&words[..i], true, &mut processed);
            } else {
                processed.extend(lab_dates);
                collect_dates(&words[..i], false, &mut exposure);
            }
        } else {
            collect_dates(&words, false, &mut exposure);
        }
    }
    [
        (FieldName::ExposureDateEdtf, exposure),
        (FieldName::LabProcessingDateEdtf, processed),
    ]
    .into_iter()
    .filter_map(|(field, dates)| {
        if dates.len() != 1 {
            return None;
        }
        dates
            .into_iter()
            .next()
            .map(|(edtf, human_label)| (field, AssertionValue::Date { edtf, human_label }))
    })
}

pub fn transcribe_back(
    root: &Path,
    transcription: BackTranscription,
    producer: ProducerVersion,
) -> Result<Vec<AssertionRecord>, EnrichError> {
    let archive = Archive::open(root)?;
    let subject = AssertionSubject::Item {};
    let evidence = Evidence {
        side: EvidenceSide::Back,
        capture_id: transcription.back_capture_id,
        literal_transcription: Some(transcription.text.clone()),
        region_px: transcription.region_px,
        coordinate_space: transcription.coordinate_space,
    };
    archive.require_item(&transcription.logical_item_id)?;
    archive.require_capture(&transcription.logical_item_id, &evidence)?;
    let field_name = match transcription.kind {
        TranscriptionKind::Caption => FieldName::CaptionText,
        TranscriptionKind::BackAddress => FieldName::BackAddressText,
    };
    let prepare = |field_name, value, evidence, asserted_by, state| {
        archive.prepare(AssertionProposal {
            producer_version: producer.clone(),
            logical_item_id: transcription.logical_item_id.clone(),
            subject: subject.clone(),
            field_name,
            value,
            evidence,
            provenance: Provenance {
                asserted_by,
                model_id: None,
                confidence: transcription.confidence,
            },
            state,
            conflicts_with_assertion_ids: Vec::new(),
        })
    };
    let mut assertions = Vec::new();
    let literal_key = AssertionKey::new(&transcription.logical_item_id, field_name, &subject);
    if archive
        .heads
        .get(&literal_key)
        .is_none_or(|head| head.state == AssertionState::Suggested)
    {
        assertions.push(prepare(
            field_name,
            AssertionValue::Text {
                text: transcription.text.clone(),
            },
            Some(evidence.clone()),
            AssertedBy::User,
            AssertionState::Suggested,
        )?);
    }
    if transcription.kind == TranscriptionKind::Caption {
        let mut inferred: BTreeMap<_, _> = date_fields(transcription.text.as_str()).collect();
        for field_name in [
            FieldName::ExposureDateEdtf,
            FieldName::LabProcessingDateEdtf,
        ] {
            let key = AssertionKey::new(&transcription.logical_item_id, field_name, &subject);
            let head = archive.heads.get(&key);
            if head.is_some_and(|head| !can_refresh(head)) {
                continue;
            }
            if let Some(value) = inferred.remove(&field_name) {
                assertions.push(prepare(
                    field_name,
                    value,
                    Some(evidence.clone()),
                    AssertedBy::RuleInference,
                    AssertionState::Suggested,
                )?);
            } else if let Some(head) = head
                && head.state == AssertionState::Suggested
                && let Some(previous) = &head.evidence
                && previous
                    .literal_transcription
                    .as_ref()
                    .is_some_and(|literal| literal != &transcription.text)
            {
                assertions.push(retract_suggestion(head, producer.clone())?);
            }
        }
    }
    commit(root, assertions)
}

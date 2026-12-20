//! Temporary in-memory series list model, independent of GUI.
//!
//! Studies are grouped by `StudyInstanceUID`. Known StudyDate values sort
//! newest first; studies without a reliable common date go last. Selection is
//! represented by the stable study/series UID pair, never by a row number.

use std::collections::{BTreeMap, BTreeSet};

use crate::series::{Catalog, Series, SliceThickness, StudyDate};
use crate::workspace::PlaceId;

/// Stable identity of a catalog series within a study session.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SeriesKey {
    pub study_instance_uid: String,
    pub series_instance_uid: String,
}

impl SeriesKey {
    pub fn new(series: &Series) -> Self {
        Self {
            study_instance_uid: series.study_instance_uid.clone(),
            series_instance_uid: series.series_instance_uid.clone(),
        }
    }
}

/// Place and revision fixed when the series list is opened. A commit is
/// applied only while the same generation and place revision are still live.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeriesListTarget {
    pub generation: u64,
    pub place: PlaceId,
    pub assignment_revision: u64,
}

/// One study group in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudyGroup {
    pub study_instance_uid: String,
    /// Reliable common YYYYMMDD date, or `None` when missing/conflicting/mixed.
    pub date: Option<String>,
    /// One-based ordinal in the sorted list, stable for this session.
    pub ordinal: usize,
    /// User-facing header. Tied or undated studies get an ordinal session tag.
    pub label: String,
    pub row_start: usize,
    pub row_count: usize,
}

/// One selectable series row with display metadata hints.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesRow {
    pub key: SeriesKey,
    /// Index in the catalog `series` vector, used only for the existing
    /// series-switch path after the key resolved.
    pub series_index: usize,
    pub series_number: Option<i64>,
    pub description: Option<String>,
    pub slice_thickness: SliceThickness,
    pub frame_count: usize,
}

impl SeriesRow {
    pub fn display_lines(&self) -> (String, String) {
        let stats = format!("{} · {}", self.thickness_label(), self.frame_count_label());
        match &self.description {
            Some(name) => (name.clone(), format!("{} · {stats}", self.number_label())),
            None => (self.number_label(), stats),
        }
    }

    pub fn number_label(&self) -> String {
        match self.series_number {
            Some(number) => format!("Серия {number}"),
            None => "Серия без номера".to_string(),
        }
    }

    pub fn thickness_label(&self) -> String {
        match self.slice_thickness {
            SliceThickness::Uniform(value) => format!("толщина {value} мм"),
            SliceThickness::Varying => "толщина разная".to_string(),
            SliceThickness::Missing => "толщина —".to_string(),
        }
    }

    pub fn frame_count_label(&self) -> String {
        format!("кадров: {}", self.frame_count)
    }
}

/// Grouped, flattened list and keyboard focus for one open session.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesListModel {
    groups: Vec<StudyGroup>,
    rows: Vec<SeriesRow>,
    focus: usize,
}

fn format_study_date(raw: &str) -> String {
    if raw.len() == 8 && raw.bytes().all(|byte| byte.is_ascii_digit()) {
        format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8])
    } else {
        raw.to_string()
    }
}

fn common_study_date(indices: &[usize], catalog: &Catalog) -> Option<String> {
    let mut date: Option<&str> = None;
    for &index in indices {
        let series = catalog.series.get(index)?;
        let StudyDate::Date(value) = &series.study_date else {
            return None;
        };
        match date {
            None => date = Some(value.as_str()),
            Some(existing) if existing != value => return None,
            Some(_) => {}
        }
    }
    date.map(str::to_string)
}

fn ordered_studies(catalog: &Catalog) -> Vec<(String, Option<String>, Vec<usize>)> {
    let mut by_study: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, series) in catalog.series.iter().enumerate() {
        by_study
            .entry(series.study_instance_uid.clone())
            .or_default()
            .push(index);
    }

    let mut raw: Vec<(String, Option<String>, Vec<usize>)> = by_study
        .into_iter()
        .map(|(study_uid, indices)| {
            let date = common_study_date(&indices, catalog);
            (study_uid, date, indices)
        })
        .collect();
    raw.sort_by(|a, b| match (&a.1, &b.1) {
        (Some(left), Some(right)) => right.cmp(left).then_with(|| a.0.cmp(&b.0)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.0.cmp(&b.0),
    });
    raw
}

fn study_label(date: &Option<String>, ordinal: usize, same_date_count: usize) -> String {
    match (date, same_date_count > 1) {
        (Some(value), false) => format_study_date(value),
        (Some(value), true) => format!("{} · сеанс {}", format_study_date(value), ordinal),
        (None, _) => format!("Дата не указана · сеанс {ordinal}"),
    }
}

/// Compact date and series caption for a grid place. It mirrors the study
/// list labels: tied or missing dates get the ordinal session tag, and no
/// study or series UID is ever shown.
pub fn compact_series_label(catalog: &Catalog, series_index: usize) -> Option<String> {
    let series = catalog.series.get(series_index)?;
    let raw = ordered_studies(catalog);
    let position = raw
        .iter()
        .position(|(study_uid, _, _)| study_uid == &series.study_instance_uid)?;
    let (_, date, _) = &raw[position];
    let same_date_count = match date {
        Some(value) => raw
            .iter()
            .filter(|(_, other, _)| other.as_deref() == Some(value.as_str()))
            .count(),
        None => 0,
    };
    let study = study_label(date, position + 1, same_date_count);
    let number = match series.series_number {
        Some(number) => format!("Серия {number}"),
        None => "Серия без номера".to_string(),
    };
    Some(format!("{study} · {number}"))
}

impl SeriesListModel {
    /// Build the list for a catalog. Focus starts on `current_series` (the
    /// session's requested series) and falls back to the first row.
    pub fn new(catalog: &Catalog, current_series: usize) -> Self {
        Self::for_assignment(catalog, Some(current_series))
    }

    /// Empty places focus the first displayed row, not catalog index zero.
    pub fn for_assignment(catalog: &Catalog, current_series: Option<usize>) -> Self {
        let raw = ordered_studies(catalog);

        let mut groups = Vec::with_capacity(raw.len());
        let mut rows = Vec::new();
        for (position, (study_uid, date, indices)) in raw.iter().enumerate() {
            let ordinal = position + 1;
            let same_date_count = match &date {
                Some(value) => raw
                    .iter()
                    .filter(|(_, other, _)| other.as_deref() == Some(value.as_str()))
                    .count(),
                None => 0,
            };
            let label = study_label(date, ordinal, same_date_count);
            let row_start = rows.len();
            for &series_index in indices {
                let Some(series) = catalog.series.get(series_index) else {
                    continue;
                };
                rows.push(SeriesRow {
                    key: SeriesKey::new(series),
                    series_index,
                    series_number: series.series_number,
                    description: series.series_description.clone(),
                    slice_thickness: series.slice_thickness,
                    frame_count: series.image_count(),
                });
            }
            groups.push(StudyGroup {
                study_instance_uid: study_uid.clone(),
                date: date.clone(),
                ordinal,
                label,
                row_start,
                row_count: rows.len() - row_start,
            });
        }

        let focus = rows
            .iter()
            .position(|row| Some(row.series_index) == current_series)
            .unwrap_or(0);
        Self {
            groups,
            rows,
            focus,
        }
    }

    pub fn groups(&self) -> &[StudyGroup] {
        &self.groups
    }

    pub fn rows(&self) -> &[SeriesRow] {
        &self.rows
    }

    pub fn rows_in_group(&self, group_index: usize) -> &[SeriesRow] {
        let Some(group) = self.groups.get(group_index) else {
            return &[];
        };
        let start = group.row_start.min(self.rows.len());
        let end = start.saturating_add(group.row_count).min(self.rows.len());
        &self.rows[start..end]
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn focused_row(&self) -> Option<&SeriesRow> {
        self.rows.get(self.focus)
    }

    pub fn focused_key(&self) -> Option<SeriesKey> {
        self.focused_row().map(|row| row.key.clone())
    }

    /// Move focus with clamping; returns true only when the row changed.
    pub fn move_focus(&mut self, delta: i32) -> bool {
        if delta == 0 || self.rows.is_empty() {
            return false;
        }
        let next =
            (self.focus as i64 + i64::from(delta)).clamp(0, (self.rows.len() - 1) as i64) as usize;
        if next == self.focus {
            return false;
        }
        self.focus = next;
        true
    }

    /// Move focus to the row with a stable key, independent of row ordering.
    pub fn focus_key(&mut self, key: &SeriesKey) -> bool {
        let Some(index) = self.rows.iter().position(|row| &row.key == key) else {
            return false;
        };
        if index == self.focus {
            return false;
        }
        self.focus = index;
        true
    }
}

/// Number of distinct studies in a catalog; used to offer the list right after
/// opening a multi-study catalog without delaying ordinary single-series views.
pub fn study_count(catalog: &Catalog) -> usize {
    catalog
        .series
        .iter()
        .map(|series| series.study_instance_uid.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::FrameRef;

    fn series(study: &str, uid: &str, number: Option<i64>, frames: usize) -> Series {
        Series {
            study_instance_uid: study.to_string(),
            series_instance_uid: uid.to_string(),
            series_number: number,
            frames: (0..frames)
                .map(|index| {
                    FrameRef::file(
                        format!("{study}-{uid}-{index}.dcm"),
                        format!("sop.{study}.{uid}.{index}"),
                        index as f64,
                    )
                })
                .collect(),
            ..Series::default()
        }
    }

    fn catalog(series: Vec<Series>) -> Catalog {
        Catalog {
            series,
            skipped: 0,
            sources_total: 1,
            sources_failed: 0,
        }
    }

    #[test]
    fn groups_sort_new_dates_first_unknown_last_and_tie_labels_use_ordinals() {
        let mut older = series("study.a", "series.1", Some(1), 2);
        older.study_date = StudyDate::Date("20240115".into());
        older.series_description = Some("Грудь".into());
        older.slice_thickness = SliceThickness::Uniform(5.0);
        let mut newer = series("study.b", "series.1", Some(1), 3);
        newer.study_date = StudyDate::Date("20240116".into());
        let mut tied = series("study.c", "series.1", Some(1), 1);
        tied.study_date = StudyDate::Date("20240115".into());
        tied.slice_thickness = SliceThickness::Varying;
        let missing = series("study.d", "series.1", Some(2), 4);
        let mut conflicting = series("study.e", "series.1", Some(3), 1);
        conflicting.study_date = StudyDate::Conflicting;

        let model =
            SeriesListModel::new(&catalog(vec![older, newer, tied, missing, conflicting]), 0);
        assert_eq!(model.groups().len(), 5);
        assert_eq!(
            model
                .groups()
                .iter()
                .map(|group| group.study_instance_uid.as_str())
                .collect::<Vec<_>>(),
            vec!["study.b", "study.a", "study.c", "study.d", "study.e"]
        );
        assert_eq!(model.groups()[0].date.as_deref(), Some("20240116"));
        assert_eq!(model.groups()[0].label, "2024-01-16");
        assert_eq!(model.groups()[1].label, "2024-01-15 · сеанс 2");
        assert_eq!(model.groups()[2].label, "2024-01-15 · сеанс 3");
        assert_eq!(model.groups()[3].label, "Дата не указана · сеанс 4");
        assert_eq!(model.groups()[4].label, "Дата не указана · сеанс 5");
        for group in model.groups() {
            assert!(!group.label.contains("свежее"));
            assert!(!group.label.contains("архив"));
        }
        assert_eq!(model.rows_in_group(0).len(), 1);
        assert_eq!(model.rows_in_group(1).len(), 1);
        assert_eq!(model.rows_in_group(3)[0].key.study_instance_uid, "study.d");
    }

    #[test]
    fn rows_show_missing_fields_and_frame_counts_without_inventing_values() {
        let mut full = series("study.a", "series.1", Some(7), 2);
        full.study_date = StudyDate::Date("20240115".into());
        full.series_description = Some("Лёгкие".into());
        full.slice_thickness = SliceThickness::Uniform(1.5);
        let mut missing = series("study.b", "series.2", None, 3);
        missing.study_date = StudyDate::Date("20240114".into());
        missing.slice_thickness = SliceThickness::Missing;
        let mut mixed = series("study.c", "series.3", Some(9), 1);
        mixed.study_date = StudyDate::Date("20240113".into());
        mixed.slice_thickness = SliceThickness::Varying;

        let model = SeriesListModel::new(&catalog(vec![full, missing, mixed]), 0);
        let rows = model.rows();
        assert_eq!(rows[0].number_label(), "Серия 7");
        assert_eq!(rows[0].description.as_deref(), Some("Лёгкие"));
        assert_eq!(rows[0].thickness_label(), "толщина 1.5 мм");
        assert_eq!(rows[0].frame_count_label(), "кадров: 2");
        assert_eq!(rows[1].number_label(), "Серия без номера");
        assert_eq!(rows[1].description, None);
        assert_eq!(rows[0].display_lines().0, "Лёгкие");
        assert!(rows[0].display_lines().1.starts_with("Серия 7 · "));
        assert_eq!(rows[1].display_lines().0, "Серия без номера");
        assert_eq!(rows[1].thickness_label(), "толщина —");
        assert_eq!(rows[1].frame_count_label(), "кадров: 3");
        assert_eq!(rows[2].thickness_label(), "толщина разная");
        assert_eq!(rows[2].frame_count_label(), "кадров: 1");
    }

    #[test]
    fn focus_starts_on_current_series_and_clamps_at_long_list_boundaries() {
        let mut items = Vec::new();
        for study in 0..3 {
            for series_index in 0..4 {
                let mut item = series(
                    &format!("study.{study}"),
                    &format!("series.{series_index}"),
                    Some(1),
                    2,
                );
                item.study_date = StudyDate::Date(format!("2024011{}", 5 - study));
                items.push(item);
            }
        }
        let catalog = catalog(items);
        let current = 9;
        let mut model = SeriesListModel::new(&catalog, current);
        assert_eq!(model.len(), 12);
        assert_eq!(model.focused_row().unwrap().series_index, current);
        assert_eq!(
            model.focused_key(),
            Some(SeriesKey::new(&catalog.series[current]))
        );

        assert!(model.move_focus(-100));
        assert_eq!(model.focus(), 0);
        assert!(!model.move_focus(-1));
        assert_eq!(model.focus(), 0);

        assert!(model.move_focus(100));
        assert_eq!(model.focus(), model.len() - 1);
        assert!(!model.move_focus(1));
        assert_eq!(model.focus(), model.len() - 1);
    }

    #[test]
    fn stable_keys_identify_same_numbered_series_across_studies() {
        let mut first = series("study.a", "series.shared", Some(1), 1);
        first.study_date = StudyDate::Date("20240114".into());
        let mut second = series("study.b", "series.shared", Some(1), 1);
        second.study_date = StudyDate::Date("20240115".into());
        let catalog = catalog(vec![first, second]);
        let mut model = SeriesListModel::new(&catalog, 0);
        assert_eq!(study_count(&catalog), 2);
        assert_eq!(model.rows()[0].series_number, Some(1));
        assert_eq!(model.rows()[1].series_number, Some(1));
        assert_ne!(model.rows()[0].key, model.rows()[1].key);
        let target = model.rows()[0].key.clone();
        assert!(model.focus_key(&target));
        assert_eq!(model.focused_key(), Some(target));
        let unknown = SeriesKey {
            study_instance_uid: "missing".into(),
            series_instance_uid: "series.shared".into(),
        };
        assert!(!model.focus_key(&unknown));
    }
}

// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Progressive skeleton + drill-down projection for window accessibility trees.
//!
//! The platform walker still reads the complete window. This module projects
//! that read into a small model-facing skeleton and re-identifies one region on
//! a later read. A drill ref is deliberately not an action token: it is an
//! opaque structural key validated against the fresh tree before a drill. Rows
//! returned by the drill carry ordinary snapshot-bound element tokens.

pub const DEFAULT_SKELETON_DEPTH: usize = 3;
pub const MAX_SKELETON_DEPTH: usize = 10;

/// One rendered row in depth-first walk order. `ordinal` is the row's position
/// in that complete rendered walk, not an actionable element index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkeletonRow {
    pub ordinal: usize,
    pub depth: usize,
    pub line: String,
    pub role: String,
    pub label: Option<String>,
    pub element_index: Option<usize>,
}

/// A region boundary visible in a skeleton or nested drill.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DrillTarget {
    pub ordinal: usize,
    pub drill_ref: String,
    pub children_count: usize,
    pub descendant_count: usize,
    pub element_index: Option<usize>,
    pub role: String,
    pub label: Option<String>,
    pub depth: usize,
}

/// The projected tree plus enough metadata for callers to project structured
/// rows consistently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkeletonProjection {
    pub markdown: String,
    pub included_ordinals: Vec<usize>,
    /// Subtract this from original row depths when rendering a drill. It is
    /// zero for a window skeleton and the root row's original depth for a drill.
    pub depth_offset: usize,
    pub drill_targets: Vec<DrillTarget>,
    /// Rows inside the selected region omitted below the skeleton depth.
    pub hidden_row_count: usize,
    pub drill_ref: Option<String>,
    pub root_ordinal: Option<usize>,
}

/// Why a drill ref cannot select a region in the fresh walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrillRefError {
    Malformed(String),
    Stale(String),
}

impl std::fmt::Display for DrillRefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(message) | Self::Stale(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for DrillRefError {}

fn fnv1a32(bytes: &[u8], mut hash: u32) -> u32 {
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

/// Stable content fingerprint for one row. The ordinal is carried separately
/// in the ref; this fingerprint catches content drift when the ordinal still
/// exists in a later tree.
fn fingerprint(row: &SkeletonRow) -> u32 {
    let mut hash = 2_166_136_261u32;
    hash = fnv1a32(row.role.as_bytes(), hash);
    hash = fnv1a32(b"\0", hash);
    hash = fnv1a32(row.label.as_deref().unwrap_or("").as_bytes(), hash);
    hash = fnv1a32(b"\0", hash);
    hash = fnv1a32(&(row.depth as u32).to_le_bytes(), hash);
    hash
}

/// The opaque ref printed on a cut row. It is valid only as a drill key, never
/// as an action target.
pub fn drill_ref(row: &SkeletonRow) -> String {
    format!("d{}-{:08x}", row.ordinal, fingerprint(row))
}

fn parse_drill_ref(reference: &str) -> Result<(usize, u32), DrillRefError> {
    let malformed = || {
        DrillRefError::Malformed(format!(
            "drill ref must have the form d<row>-<8 hex digits>; got {reference:?}. Take a fresh skeleton and copy the drill value exactly."
        ))
    };
    let body = reference.strip_prefix('d').ok_or_else(malformed)?;
    let (ordinal, hex) = body.split_once('-').ok_or_else(malformed)?;
    if hex.len() != 8 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(malformed());
    }
    let ordinal = ordinal.parse::<usize>().map_err(|_| malformed())?;
    let fingerprint = u32::from_str_radix(hex, 16).map_err(|_| malformed())?;
    Ok((ordinal, fingerprint))
}

fn descendant_end(rows: &[SkeletonRow], ordinal: usize) -> usize {
    let depth = rows[ordinal].depth;
    let mut end = ordinal + 1;
    while end < rows.len() && rows[end].depth > depth {
        end += 1;
    }
    end
}

fn descendant_count(rows: &[SkeletonRow], ordinal: usize) -> usize {
    descendant_end(rows, ordinal).saturating_sub(ordinal + 1)
}

fn direct_child_count(rows: &[SkeletonRow], ordinal: usize) -> usize {
    let end = descendant_end(rows, ordinal);
    let child_depth = rows[ordinal].depth + 1;
    rows[ordinal + 1..end]
        .iter()
        .filter(|row| row.depth == child_depth)
        .count()
}

fn locate_drill_root(rows: &[SkeletonRow], reference: &str) -> Result<usize, DrillRefError> {
    let (ordinal, expected) = parse_drill_ref(reference)?;
    let Some(row) = rows.get(ordinal) else {
        return Err(DrillRefError::Stale(format!(
            "drill ref {reference} is stale: the fresh tree has no row {ordinal}. Take a new skeleton."
        )));
    };
    if row.ordinal != ordinal || fingerprint(row) != expected {
        return Err(DrillRefError::Stale(format!(
            "drill ref {reference} is stale: the row it named changed or moved. Take a new skeleton."
        )));
    }
    Ok(ordinal)
}

/// Rebase raw accessibility depths onto the emitted row topology. Platform
/// walkers often omit unnamed wrapper containers, so raw depths can jump from
/// 0 to 5; a fixed skeleton depth would otherwise render only the window.
/// The emitted tree already presents those rows as nested, so the skeleton
/// uses the same inferred topology consistently.
pub fn normalize_emitted_depths(rows: &mut [SkeletonRow]) {
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for row in rows {
        let raw_depth = row.depth;
        while stack
            .last()
            .is_some_and(|(stack_raw, _)| *stack_raw >= raw_depth)
        {
            stack.pop();
        }
        let normalized = stack
            .last()
            .map(|(_, parent_normalized)| parent_normalized + 1)
            .unwrap_or(0);
        row.depth = normalized;
        stack.push((raw_depth, normalized));
    }
}

/// Project a complete depth-first row list. Without `drill`, the root is the
/// window and rows deeper than `depth` are omitted. With `drill`, the validated
/// root row itself becomes depth zero and only its subtree is projected; the
/// same relative depth cap then applies inside that region.
pub fn project_skeleton(
    rows: &[SkeletonRow],
    depth: usize,
    drill: Option<&str>,
) -> Result<SkeletonProjection, DrillRefError> {
    let depth = depth.clamp(1, MAX_SKELETON_DEPTH);
    let (root_ordinal, root_depth, scan_start, scan_end, drill_reference) = match drill {
        Some(reference) => {
            let root = locate_drill_root(rows, reference)?;
            (
                Some(root),
                rows[root].depth,
                root,
                descendant_end(rows, root),
                Some(reference.to_owned()),
            )
        }
        None => (None, 0, 0, rows.len(), None),
    };

    let mut markdown = String::new();
    let mut included_ordinals = Vec::new();
    let mut drill_targets = Vec::new();
    let mut hidden_row_count = 0usize;

    for ordinal in scan_start..scan_end {
        let row = &rows[ordinal];
        let relative_depth = row.depth.saturating_sub(root_depth);
        if relative_depth > depth {
            hidden_row_count += 1;
            continue;
        }
        included_ordinals.push(ordinal);
        let mut line = row.line.clone();
        let descendants = descendant_count(rows, ordinal);
        if descendants > 0 && relative_depth == depth {
            let children = direct_child_count(rows, ordinal);
            let reference = drill_ref(row);
            line.push_str(&format!(
                " [children_count={children} descendant_count={descendants} drill={reference}]"
            ));
            drill_targets.push(DrillTarget {
                ordinal,
                drill_ref: reference,
                children_count: children,
                descendant_count: descendants,
                element_index: row.element_index,
                role: row.role.clone(),
                label: row.label.clone(),
                depth: row.depth,
            });
        }
        for _ in 0..relative_depth {
            markdown.push_str("  ");
        }
        markdown.push_str(&line);
        markdown.push('\n');
    }

    Ok(SkeletonProjection {
        markdown,
        included_ordinals,
        depth_offset: root_depth,
        drill_targets,
        hidden_row_count,
        drill_ref: drill_reference,
        root_ordinal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        ordinal: usize,
        depth: usize,
        role: &str,
        label: Option<&str>,
        element_index: Option<usize>,
    ) -> SkeletonRow {
        let index = element_index
            .map(|index| format!("[{index}] "))
            .unwrap_or_default();
        let label_text = label
            .map(|label| format!(" \"{label}\""))
            .unwrap_or_default();
        SkeletonRow {
            ordinal,
            depth,
            line: format!("- {index}{role}{label_text}"),
            role: role.to_owned(),
            label: label.map(str::to_owned),
            element_index,
        }
    }

    fn fixture() -> Vec<SkeletonRow> {
        vec![
            row(0, 0, "Window", Some("App"), None),
            row(1, 1, "Pane", Some("Sidebar"), None),
            row(2, 2, "Group", Some("Accounts"), None),
            row(3, 3, "Button", Some("One"), Some(0)),
            row(4, 4, "Text", Some("One detail"), None),
            row(5, 4, "Button", Some("Open"), Some(1)),
            row(6, 3, "Button", Some("Two"), Some(2)),
            row(7, 2, "Group", Some("General"), None),
            row(8, 3, "Button", Some("Save"), Some(3)),
        ]
    }

    #[test]
    fn skeleton_caps_depth_and_marks_cut_containers() {
        let rows = fixture();
        let projection = project_skeleton(&rows, 2, None).unwrap();
        assert_eq!(projection.included_ordinals, vec![0, 1, 2, 7]);
        assert_eq!(projection.hidden_row_count, 5);
        assert_eq!(projection.drill_targets.len(), 2);
        let target = &projection.drill_targets[0];
        assert_eq!(target.ordinal, 2);
        assert_eq!(target.children_count, 2);
        assert_eq!(target.descendant_count, 4);
        assert!(projection.markdown.contains("children_count=2"));
        assert!(projection.markdown.contains("descendant_count=4"));
        assert!(projection.markdown.contains("drill=d2-"));
        assert!(!projection.markdown.contains("One detail"));
        assert!(projection.markdown.contains("General"));
    }

    #[test]
    fn drill_selects_only_the_region_and_rebases_indentation() {
        let rows = fixture();
        let reference = drill_ref(&rows[2]);
        let projection = project_skeleton(&rows, 1, Some(&reference)).unwrap();
        assert_eq!(projection.root_ordinal, Some(2));
        assert_eq!(projection.depth_offset, 2);
        assert_eq!(projection.included_ordinals, vec![2, 3, 6]);
        assert!(projection.markdown.starts_with("- Group \"Accounts\""));
        assert!(projection.markdown.contains("  - [0] Button \"One\""));
        assert!(!projection.markdown.contains("Sidebar"));
        assert!(!projection.markdown.contains("General"));
        let nested = &projection.drill_targets[0];
        assert_eq!(nested.ordinal, 3);
        assert_eq!(nested.children_count, 2);
    }

    #[test]
    fn drill_rejects_stale_refs_instead_of_selecting_the_wrong_row() {
        let mut rows = fixture();
        let reference = drill_ref(&rows[2]);
        rows[2].label = Some("Renamed".to_owned());
        let error = project_skeleton(&rows, 2, Some(&reference)).unwrap_err();
        assert!(matches!(error, DrillRefError::Stale(_)));
    }

    #[test]
    fn drill_rejects_malformed_and_missing_refs() {
        let rows = fixture();
        assert!(matches!(
            project_skeleton(&rows, 2, Some("not-a-ref")).unwrap_err(),
            DrillRefError::Malformed(_)
        ));
        let missing = format!("d{}-00000000", rows.len() + 10);
        assert!(matches!(
            project_skeleton(&rows, 2, Some(&missing)).unwrap_err(),
            DrillRefError::Stale(_)
        ));
    }

    #[test]
    fn full_depth_boundary_includes_the_cut_row_itself() {
        let rows = fixture();
        let projection = project_skeleton(&rows, 1, None).unwrap();
        assert_eq!(projection.included_ordinals, vec![0, 1]);
        assert_eq!(projection.drill_targets[0].ordinal, 1);
        assert_eq!(projection.drill_targets[0].children_count, 2);
    }

    #[test]
    fn emitted_depth_normalization_removes_wrapper_gaps() {
        let mut rows = vec![
            row(0, 0, "Window", Some("App"), None),
            row(1, 5, "Button", Some("Save"), Some(0)),
            row(2, 6, "Group", Some("Tools"), None),
            row(3, 7, "Button", Some("Pencil"), Some(1)),
            row(4, 4, "Slider", Some("Size"), Some(2)),
        ];
        normalize_emitted_depths(&mut rows);
        assert_eq!(
            rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 1]
        );
    }
}

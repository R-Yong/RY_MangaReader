// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pure page-group calculations used by the reader.
//!
//! Page indexes are zero-based internally. The empty cover leaf is a layout
//! concept and is deliberately not represented as a page index.

/// Returns the first content page in the spread containing `page`.
///
/// With spreads disabled, each page is its own group. In cover mode page 0 is
/// shown alone and the remaining pages are grouped as (1, 2), (3, 4), etc.
/// Without cover mode the groups are (0, 1), (2, 3), etc. Out-of-range page
/// indexes are clamped to the last page; an empty book returns 0.
pub(crate) fn group_start(
    page: usize,
    page_count: usize,
    spread: bool,
    cover_alone: bool,
) -> usize {
    if page_count == 0 {
        return 0;
    }

    let page = page.min(page_count - 1);
    if !spread || (cover_alone && page == 0) {
        return page;
    }

    if cover_alone {
        1 + ((page - 1) / 2) * 2
    } else {
        (page / 2) * 2
    }
}

/// Returns the content page indexes in the group containing `page`.
pub(crate) fn group_pages(
    page: usize,
    page_count: usize,
    spread: bool,
    cover_alone: bool,
) -> Vec<usize> {
    if page_count == 0 {
        return Vec::new();
    }

    let start = group_start(page, page_count, spread, cover_alone);
    let end = if spread && !(cover_alone && start == 0) {
        start.saturating_add(2).min(page_count)
    } else {
        start.saturating_add(1).min(page_count)
    };
    (start..end).collect()
}

/// Returns the first page of the preceding group, if one exists.
pub(crate) fn previous_group_start(
    page: usize,
    page_count: usize,
    spread: bool,
    cover_alone: bool,
) -> Option<usize> {
    if page_count == 0 || page == 0 {
        return None;
    }

    Some(group_start(page - 1, page_count, spread, cover_alone))
}

#[cfg(test)]
mod tests {
    use super::{group_pages, group_start, previous_group_start};

    #[test]
    fn cover_page_is_alone_then_pages_are_paired() {
        assert_eq!(group_pages(0, 5, true, true), vec![0]);
        assert_eq!(group_pages(1, 5, true, true), vec![1, 2]);
        assert_eq!(group_pages(2, 5, true, true), vec![1, 2]);
        assert_eq!(group_pages(3, 5, true, true), vec![3, 4]);
        assert_eq!(group_pages(4, 5, true, true), vec![3, 4]);
    }

    #[test]
    fn non_cover_spreads_pair_from_first_page() {
        assert_eq!(group_pages(0, 5, true, false), vec![0, 1]);
        assert_eq!(group_pages(1, 5, true, false), vec![0, 1]);
        assert_eq!(group_pages(2, 5, true, false), vec![2, 3]);
        assert_eq!(group_pages(4, 5, true, false), vec![4]);
    }

    #[test]
    fn single_page_mode_and_empty_books_are_safe() {
        assert_eq!(group_pages(3, 5, false, true), vec![3]);
        assert_eq!(group_pages(0, 0, true, true), Vec::<usize>::new());
        assert_eq!(group_start(10, 4, true, false), 2);
    }

    #[test]
    fn previous_group_obeys_cover_boundary() {
        assert_eq!(previous_group_start(0, 5, true, true), None);
        assert_eq!(previous_group_start(1, 5, true, true), Some(0));
        assert_eq!(previous_group_start(3, 5, true, true), Some(1));
    }
}

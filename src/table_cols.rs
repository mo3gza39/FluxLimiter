//! Column widths for the applications table.

/// Split `space` over columns that each need `needs[i]` to show
/// their content. All columns are equally wide, so their centres
/// are evenly spaced; when that is too narrow for some, those
/// keep what they need and the others share the rest equally.
/// Only when even the needs do not fit does everything shrink,
/// in proportion.
pub fn column_widths(needs: &[f32], space: f32) -> Vec<f32> {
    let total: f32 = needs.iter().sum();
    if needs.is_empty() || total <= 0.0 {
        return vec![0.0; needs.len()];
    }
    if total >= space {
        return needs.iter().map(|n| n * space / total).collect();
    }
    // Widest need first: give a column its need while the equal
    // share of what is left is smaller than that.
    let mut sorted = needs.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let (mut left, mut n) = (space, sorted.len());
    for need in &sorted {
        if *need <= left / n as f32 || n == 1 {
            break;
        }
        left -= need;
        n -= 1;
    }
    let share = left / n as f32;
    needs.iter().map(|&need| need.max(share)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(v: &[f32]) -> f32 {
        v.iter().sum()
    }

    #[test]
    fn equal_when_there_is_room() {
        let w = column_widths(&[70.0, 40.0, 66.0], 300.0);
        assert_eq!(w, vec![100.0; 3]);
    }

    #[test]
    fn a_wide_column_keeps_its_need_and_the_rest_share_equally() {
        let w = column_widths(&[90.0, 30.0, 40.0], 190.0);
        assert_eq!(w, vec![90.0, 50.0, 50.0]);
    }

    #[test]
    fn always_fills_the_space_exactly() {
        let needs = [76.0, 76.0, 72.0, 72.0, 66.0, 40.0, 74.0];
        for space in [200.0, 476.0, 480.0, 500.0, 531.0, 532.0, 900.0] {
            let w = column_widths(&needs, space);
            assert!((sum(&w) - space).abs() < 0.01, "{space}: {w:?}");
            if space >= sum(&needs) {
                assert!(w.iter().zip(&needs).all(|(w, n)| w >= n));
            }
        }
        assert!(column_widths(&[], 100.0).is_empty());
    }
}

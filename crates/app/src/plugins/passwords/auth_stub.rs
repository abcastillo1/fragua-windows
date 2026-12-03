//! Windows: no Windows Hello prompt wired up yet, so protected actions are refused.

pub fn authenticate(_reason: &str) -> bool {
    false
}

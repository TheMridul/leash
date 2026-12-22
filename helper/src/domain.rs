#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BatteryStatus {
    pub percentage: u8,
    pub power_code: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observation {
    Battery(BatteryStatus),
    Unavailable,
    /// The DPI button changed the active stage (zero-based) on the mouse.
    Dpi {
        active_index: u8,
        count: u8,
    },
}

pub const STAGES: usize = 6;

/// Both button events and settings replies pack the active index above the stage count.
pub fn dpi_selection(packed: u8) -> Option<(u8, u8)> {
    let (active, count) = (packed >> 4, packed & 0x0f);
    (active < count && count <= STAGES as u8).then_some((active, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enabled_dpi_stages_have_a_selection() {
        let mut valid = 0;
        for packed in 0..=255 {
            if let Some((index, count)) = dpi_selection(packed) {
                assert!((1..=6).contains(&count));
                assert!(index < count);
                assert_eq!(index * 16 + count, packed);
                valid += 1;
            }
        }
        assert_eq!(valid, 1 + 2 + 3 + 4 + 5 + 6);
    }
}

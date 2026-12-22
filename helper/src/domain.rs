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

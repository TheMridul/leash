use crate::domain::{BatteryStatus, Observation};

pub const WIRE_LEN: usize = 33;

#[derive(Debug, Eq, PartialEq)]
pub enum DecodeError {
    WrongLength(usize),
    UnknownReport,
    DeviceError(u8),
    InvalidPercentage(u8),
}

pub fn decode_wire_report(wire: &[u8]) -> Result<Observation, DecodeError> {
    match wire.len() {
        // Linux hidraw omits a report-ID byte for an unnumbered input report.
        32 => decode_payload(wire),
        // Captures and synthetic fixtures may include the zero report ID.
        WIRE_LEN if wire[0] == 0 => decode_payload(&wire[1..]),
        WIRE_LEN => Err(DecodeError::UnknownReport),
        length => Err(DecodeError::WrongLength(length)),
    }
}

fn decode_payload(payload: &[u8]) -> Result<Observation, DecodeError> {
    match payload.get(..2) {
        Some([0x30, status]) => {
            if *status != 0 {
                return Err(DecodeError::DeviceError(*status));
            }
            if payload[14] == 0 {
                return Ok(Observation::Unavailable);
            }
            // The app passes byte 13 to SetBatteryInfo as the percentage (0x4345cb).
            let percentage = payload[13];
            if percentage > 100 {
                return Err(DecodeError::InvalidPercentage(percentage));
            }
            Ok(Observation::Battery(BatteryStatus {
                percentage,
                power_code: payload[12],
            }))
        }
        Some([0xd1, 0x01]) => {
            let percentage = payload[2];
            if percentage > 100 {
                return Err(DecodeError::InvalidPercentage(percentage));
            }
            Ok(Observation::Battery(BatteryStatus {
                percentage,
                power_code: payload[3],
            }))
        }
        Some([0xd2, stages]) => {
            let (active_index, count) = (stages >> 4, stages & 0x0f);
            if !(1..=6).contains(&count) || active_index >= count {
                return Err(DecodeError::UnknownReport);
            }
            Ok(Observation::Dpi {
                active_index,
                count,
            })
        }
        _ => Err(DecodeError::UnknownReport),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_report(percentage: u8, power_code: u8, available: u8) -> [u8; WIRE_LEN] {
        let mut report = [0; WIRE_LEN];
        report[1] = 0x30;
        report[13] = power_code;
        report[14] = percentage;
        report[15] = available;
        report
    }

    // Reply captured from the receiver on 2026-12-17 with the mouse at 60%.
    const CAPTURED_STATUS: [u8; 32] = [
        0x30, 0x00, 0x01, 0x0b, 0x4d, 0x31, 0x35, 0x32, 0x01, 0x23, 0x11, 0xaa, 0x00, 0x3c, 0x01,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x01,
    ];

    #[test]
    fn decodes_captured_status_reply() {
        assert_eq!(
            decode_wire_report(&CAPTURED_STATUS),
            Ok(Observation::Battery(BatteryStatus {
                percentage: 60,
                power_code: 0,
            }))
        );
    }

    #[test]
    fn asleep_status_reply_is_a_device_error() {
        let mut report = [0; 32];
        report[0] = 0x30;
        report[1] = 0x02;
        assert_eq!(
            decode_wire_report(&report),
            Err(DecodeError::DeviceError(2))
        );
    }

    #[test]
    fn decodes_available_battery() {
        let report = status_report(73, 0, 1);
        assert_eq!(
            decode_wire_report(&report),
            Ok(Observation::Battery(BatteryStatus {
                percentage: 73,
                power_code: 0,
            }))
        );
    }

    #[test]
    fn decodes_linux_unnumbered_input_report() {
        let report = status_report(73, 0, 1);
        assert_eq!(
            decode_wire_report(&report[1..]),
            Ok(Observation::Battery(BatteryStatus {
                percentage: 73,
                power_code: 0,
            }))
        );
    }

    #[test]
    fn availability_is_not_fabricated_as_zero_percent() {
        let report = status_report(0, 0, 0);
        assert_eq!(decode_wire_report(&report), Ok(Observation::Unavailable));
    }

    #[test]
    fn rejects_impossible_percentage() {
        let report = status_report(101, 0, 1);
        assert_eq!(
            decode_wire_report(&report),
            Err(DecodeError::InvalidPercentage(101))
        );
    }

    #[test]
    fn decodes_dpi_button_event() {
        // Captured 2026-12-17 when the DPI button moved the mouse to 3200 DPI.
        let mut report = [0; 32];
        report[0] = 0xd2;
        report[1] = 0x25;
        report[2] = 0x40;
        assert_eq!(
            decode_wire_report(&report),
            Ok(Observation::Dpi {
                active_index: 2,
                count: 5
            })
        );
    }

    #[test]
    fn decodes_passive_connection_battery_report() {
        let mut report = [0; 32];
        report[0] = 0xd1;
        report[1] = 0x01;
        report[2] = 0x57;
        report[3] = 0;
        assert_eq!(
            decode_wire_report(&report),
            Ok(Observation::Battery(BatteryStatus {
                percentage: 87,
                power_code: 0,
            }))
        );
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_unnumbered_32_byte_payloads_are_accepted(
            payload in any::<[u8; 32]>(),
            id in 1u8..=255,
            bytes in prop::collection::vec(any::<u8>(), 0..100),
        ) {
            let mut numbered = [0; 33];
            numbered[1..].copy_from_slice(&payload);
            prop_assert_eq!(decode_wire_report(&numbered), decode_wire_report(&payload));
            numbered[0] = id;
            prop_assert_eq!(decode_wire_report(&numbered), Err(DecodeError::UnknownReport));
            if !matches!(bytes.len(), 32 | 33) {
                prop_assert_eq!(decode_wire_report(&bytes), Err(DecodeError::WrongLength(bytes.len())));
            }
        }

        #[test]
        fn status_and_connection_agree_on_battery_and_power(
            mut payload in any::<[u8; 32]>(),
            percentage: u8,
            power_code: u8,
        ) {
            let expected = if percentage <= 100 {
                Ok(Observation::Battery(BatteryStatus { percentage, power_code }))
            } else {
                Err(DecodeError::InvalidPercentage(percentage))
            };
            payload[..2].copy_from_slice(&[0x30, 0]);
            payload[12..15].copy_from_slice(&[power_code, percentage, 1]);
            prop_assert_eq!(&decode_wire_report(&payload), &expected);
            payload[..4].copy_from_slice(&[0xd1, 1, percentage, power_code]);
            prop_assert_eq!(decode_wire_report(&payload), expected);
        }

        #[test]
        fn dpi_events_only_select_enabled_stages(mut payload in any::<[u8; 32]>()) {
            payload[0] = 0xd2;
            let active_index = payload[1] / 16;
            let count = payload[1] % 16;
            let expected = if active_index < count && count <= 6 {
                Ok(Observation::Dpi { active_index, count })
            } else {
                Err(DecodeError::UnknownReport)
            };
            prop_assert_eq!(decode_wire_report(&payload), expected);
        }
    }
}

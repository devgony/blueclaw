//! The optional firmware module's GATT service (`firmware/`): where the
//! keyboard sends its input and which layer is active.

use bluest::Uuid;

pub const SERVICE: Uuid = Uuid::from_u128(0xb1ec1a00_9f2e_4d6b_8c1a_6f3d2e5a7c90);
pub const STATE: Uuid = Uuid::from_u128(0xb1ec1a01_9f2e_4d6b_8c1a_6f3d2e5a7c90);
pub const HOST_PROFILE: Uuid = Uuid::from_u128(0xb1ec1a02_9f2e_4d6b_8c1a_6f3d2e5a7c90);

const VERSION: u8 = 1;
/// The firmware answers this when the reading connection is not one of its
/// host profiles.
const NO_PROFILE: u8 = 0xFF;

/// Where the keyboard sends what is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    None,
    Usb,
    /// To the host bonded on this BLE profile.
    Ble {
        profile: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub output: Output,
    /// BLE profile selected on the keyboard, whether or not it is the output.
    pub profile: u8,
    /// Highest active keymap layer.
    pub layer: u8,
}

impl State {
    /// Decodes the `state` characteristic. `None` for a format version this
    /// build does not know: firmware and app are updated separately.
    pub fn decode(value: &[u8]) -> Option<Self> {
        let &[VERSION, transport, profile, layer] = value else {
            return None;
        };
        let output = match transport {
            0 => Output::None,
            1 => Output::Usb,
            2 => Output::Ble { profile },
            _ => return None,
        };
        Some(Self {
            output,
            profile,
            layer,
        })
    }
}

/// Decodes the `host_profile` characteristic: the profile this host is bonded
/// on.
pub fn host_profile(value: &[u8]) -> Option<u8> {
    match value {
        &[profile] if profile != NO_PROFILE => Some(profile),
        _ => None,
    }
}

/// Whose keystrokes these are, from this host's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// This host receives the input.
    Here,
    /// Another BLE host receives it.
    Elsewhere,
    /// The BLE profile is known but this host's profile could not be identified.
    Unknown,
    /// The keyboard types over USB, to whichever machine it is plugged into.
    Usb,
    /// The keyboard has no output selected.
    Nowhere,
}

pub fn focus(state: State, host_profile: Option<u8>) -> Focus {
    match state.output {
        Output::Ble { profile } if host_profile == Some(profile) => Focus::Here,
        Output::Ble { .. } if host_profile.is_some() => Focus::Elsewhere,
        Output::Ble { .. } => Focus::Unknown,
        Output::Usb => Focus::Usb,
        Output::None => Focus::Nowhere,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_bytes_decode_in_firmware_order() {
        assert_eq!(
            State::decode(&[1, 2, 3, 4]),
            Some(State {
                output: Output::Ble { profile: 3 },
                profile: 3,
                layer: 4
            })
        );
        assert_eq!(
            State::decode(&[1, 1, 0, 2]),
            Some(State {
                output: Output::Usb,
                profile: 0,
                layer: 2
            })
        );
        assert_eq!(
            State::decode(&[1, 0, 1, 0]),
            Some(State {
                output: Output::None,
                profile: 1,
                layer: 0
            })
        );
    }

    #[test]
    fn unknown_formats_are_refused() {
        assert_eq!(State::decode(&[2, 2, 0, 0]), None);
        assert_eq!(State::decode(&[1, 9, 0, 0]), None);
        assert_eq!(State::decode(&[1, 2, 0]), None);
        assert_eq!(State::decode(&[1, 2, 0, 0, 0]), None);
    }

    #[test]
    fn usb_output_is_not_this_host_even_on_its_own_profile() {
        let usb = State::decode(&[1, 1, 0, 0]).unwrap();
        assert_eq!(focus(usb, Some(0)), Focus::Usb);

        let ble = State::decode(&[1, 2, 0, 0]).unwrap();
        assert_eq!(focus(ble, Some(0)), Focus::Here);
        assert_eq!(focus(ble, Some(1)), Focus::Elsewhere);
        assert_eq!(focus(ble, None), Focus::Unknown);
    }

    #[test]
    fn host_profile_knows_the_firmwares_no_profile_marker() {
        assert_eq!(host_profile(&[2]), Some(2));
        assert_eq!(host_profile(&[0xFF]), None);
        assert_eq!(host_profile(&[]), None);
    }
}

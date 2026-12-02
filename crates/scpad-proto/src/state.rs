//! The controller state an app feeds in. Plain data in the controller's own conventions;
//! each backend converts on output.

/// Every button and touch-sensor bit of the controller, in the controller's own bit order
/// (the button field of its input reports, verified on hardware), so an app can pass its
/// (remapped) button field as is.
///
/// Naming note: bit 6 is `Menu` (the right small button, Start) and bit 14 is `View` (the left
/// small button, Back). SDL's `controller_constants.h` names these two the other way round, but
/// maps the same bits to the same SDL buttons (bit 6 -> START, bit 14 -> BACK).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    A,
    B,
    X,
    Y,
    Qam,
    R3,
    Menu,
    R4,
    R5,
    Rb,
    DpadDown,
    DpadRight,
    DpadLeft,
    DpadUp,
    View,
    L3,
    Steam,
    L4,
    L5,
    Lb,
    RightStickTouch,
    RightPadTouch,
    RightPadClick,
    RightTriggerClick,
    LeftStickTouch,
    LeftPadTouch,
    LeftPadClick,
    LeftTriggerClick,
    RightGrip,
    LeftGrip,
}

impl Button {
    pub const ALL: [Button; 30] = [
        Button::A,
        Button::B,
        Button::X,
        Button::Y,
        Button::Qam,
        Button::R3,
        Button::Menu,
        Button::R4,
        Button::R5,
        Button::Rb,
        Button::DpadDown,
        Button::DpadRight,
        Button::DpadLeft,
        Button::DpadUp,
        Button::View,
        Button::L3,
        Button::Steam,
        Button::L4,
        Button::L5,
        Button::Lb,
        Button::RightStickTouch,
        Button::RightPadTouch,
        Button::RightPadClick,
        Button::RightTriggerClick,
        Button::LeftStickTouch,
        Button::LeftPadTouch,
        Button::LeftPadClick,
        Button::LeftTriggerClick,
        Button::RightGrip,
        Button::LeftGrip,
    ];

    /// Bit in [`PadState::buttons`].
    pub const fn bit(self) -> u32 {
        self as u32
    }
}

/// One trackpad. Coordinates -32768..=32767, +X right, **+Y up** (as the controller reports).
/// Touching is the `LeftPadTouch` / `RightPadTouch` button; `pressure` 0..=32767.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Touch {
    pub x: i16,
    pub y: i16,
    pub pressure: u16,
}

/// One IMU sample in the controller's own axes, as the controller reports them.
/// Ranges (SDL's Triton driver): accelerometer ±2 g, gyro ±2000 °/s, both over ±32768.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Imu {
    /// Microseconds, wrapping. A new value means a new sample.
    pub timestamp_us: u32,
    pub accel: [i16; 3],
    pub gyro: [i16; 3],
}

pub const ACCEL_RANGE_G: u16 = 2;
pub const GYRO_RANGE_DPS: u16 = 2000;
/// Time between IMU samples. 4032 µs is SDL's `TRITON_SENSOR_UPDATE_INTERVAL_US`.
pub const POLL_INTERVAL_US: u16 = 4032;

/// Battery, as SInput reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Power {
    #[default]
    Unknown,
    NoBattery,
    Charging(u8),
    Charged,
    OnBattery(u8),
}

/// Everything the virtual pad reports, after the app's remapping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadState {
    /// Bit i = `Button::ALL[i]` (the controller's own bit order).
    pub buttons: u32,
    /// -32768..=32767, +X right, **+Y up** (controller convention; flipped on output).
    pub left_stick: [i16; 2],
    pub right_stick: [i16; 2],
    /// 0..=32767.
    pub left_trigger: i16,
    pub right_trigger: i16,
    pub left_pad: Touch,
    pub right_pad: Touch,
    pub imu: Imu,
    pub power: Power,
}

impl PadState {
    pub fn pressed(&self, b: Button) -> bool {
        self.buttons & (1 << b.bit()) != 0
    }

    pub fn set(&mut self, b: Button, down: bool) {
        if down {
            self.buttons |= 1 << b.bit();
        } else {
            self.buttons &= !(1 << b.bit());
        }
    }

    /// The same state with every control released and centred; IMU and power kept.
    /// Sent before a pad is removed so no game is left holding a button.
    pub fn neutral(&self) -> PadState {
        PadState {
            imu: self.imu,
            power: self.power,
            ..PadState::default()
        }
    }
}

/// Up-positive to down-positive without overflowing at -32768.
pub const fn flip(v: i16) -> i16 {
    v.saturating_neg()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_follow_the_list() {
        for (i, b) in Button::ALL.iter().enumerate() {
            assert_eq!(b.bit(), i as u32);
        }
        assert_eq!(Button::Menu.bit(), 6, "hardware-verified");
        assert_eq!(Button::View.bit(), 14, "hardware-verified");
    }

    #[test]
    fn set_and_neutral() {
        let mut s = PadState::default();
        s.set(Button::LeftGrip, true);
        s.left_stick = [100, -100];
        s.imu.timestamp_us = 7;
        assert!(s.pressed(Button::LeftGrip));
        let n = s.neutral();
        assert_eq!(n.buttons, 0);
        assert_eq!(n.left_stick, [0, 0]);
        assert_eq!(n.imu.timestamp_us, 7);
        assert_eq!(flip(i16::MIN), i16::MAX);
    }
}

pub mod badge;
pub mod button;
pub mod icon;
pub mod surface;
pub mod typography;

pub use crate::tokens::MIN_POINTER_TARGET_PX;
pub use badge::*;
pub use button::*;
pub use icon::*;
pub use surface::*;
pub use typography::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_pointer_target_meets_wcag_24px_floor() {
        assert_eq!(MIN_POINTER_TARGET_PX, 24.0);
        const {
            assert!(MIN_POINTER_TARGET_PX >= 24.0);
        }
    }
}

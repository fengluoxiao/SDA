//! Shared validated monitor controls; renderer owns processing and queues.
pub use sda_headphone::monitor::{Settings,Output};
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bypass_and_controls_preserve_ear_relationship() {
        let mut s = Settings::default();
        s.outputs.insert(
            "FrontLeft".into(),
            Output {
                trim_db: -6.0,
                delay_ms: 1.0,
                invert: true,
                muted: false,
            },
        );
        let pair = (vec![1.0, 0.5], vec![-0.25, 0.75]);
        assert_eq!(s.filter("FrontLeft", pair.clone()), pair);
        s.enabled = true;
        let (l, r) = s.filter("FrontLeft", pair);
        assert_eq!(l.len(), 50);
        assert!(l[..48].iter().all(|x| *x == 0.0));
        assert!((l[48] + 0.5011872).abs() < 1e-6);
        assert!((r[48] / l[48] + 0.25).abs() < 1e-6);
        s.dim = true;
        assert!((s.master_gain() - 0.1).abs() < 1e-6);
        s.muted = true;
        assert_eq!(s.master_gain(), 0.0);
        s.outputs.get_mut("FrontLeft").unwrap().delay_ms = f32::NAN;
        assert!(s.validate().is_err());
    }
    #[test]
    fn room_alignment_survives_monitor_bypass_without_monitor_controls() {
        let mut s = Settings::default();
        s.outputs.insert(
            "RearLeft".into(),
            Output {
                trim_db: -6.0,
                delay_ms: 1.0,
                invert: true,
                muted: true,
            },
        );
        let pair = (vec![1.0, 0.5], vec![-0.25, 0.75]);

        let (left, right) = s.alignment_filter("RearLeft", pair.clone());
        assert_eq!(left.len(), 50);
        assert!(left[..48].iter().all(|x| *x == 0.0));
        assert!((left[48] - 0.5011872).abs() < 1e-6);
        assert!((right[48] + 0.1252968).abs() < 1e-6);
        assert_eq!(
            s.filter("RearLeft", pair.clone()),
            pair,
            "monitor controls remain bypassed"
        );

        s.enabled = true;
        let (left, right) = s.filter("RearLeft", pair);
        assert!(left.iter().all(|x| *x == 0.0));
        assert!(right.iter().all(|x| *x == 0.0));
        assert_eq!(s.max_alignment_delay(), 48);
    }
}

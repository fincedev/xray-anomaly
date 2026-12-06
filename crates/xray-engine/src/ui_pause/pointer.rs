use std::time::Instant;

#[derive(Default)]
pub(super) struct MenuPointer(Option<Sample>);

#[derive(Clone, Copy)]
struct Sample {
    position: (f32, f32),
    size: [u32; 2],
    time: Instant,
}

impl MenuPointer {
    pub fn position(&self) -> Option<(f32, f32)> {
        self.0.map(|sample| sample.position)
    }

    pub fn update(
        &mut self,
        target: (f32, f32),
        size: [u32; 2],
        time: Instant,
        smooth: bool,
    ) -> (f32, f32) {
        let within_client =
            |(x, y)| (0.0..size[0] as f32).contains(&x) && (0.0..size[1] as f32).contains(&y);
        let mut position = target;
        if smooth
            && within_client(target)
            && let Some(previous) = self.0
            && previous.size == size
            && within_client(previous.position)
        {
            // A time constant keeps the filter consistent across menu frame rates.
            let dt = time.saturating_duration_since(previous.time).as_secs_f32();
            let remaining = (-dt / 0.024).exp();
            let filter = |last: f32, next: f32| {
                let offset = (last - next) * remaining;
                if offset.abs() < 0.25 {
                    next
                } else {
                    next + offset
                }
            };
            position = (
                filter(previous.position.0, target.0),
                filter(previous.position.1, target.1),
            );
        }
        self.0 = Some(Sample {
            position,
            size,
            time,
        });
        position
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn direct_input_snaps_and_smoothing_decays_by_time() {
        let t = Instant::now();
        let size = [1024, 768];
        let start = (100.0, 200.0);
        let target = (300.0, 400.0);
        let mut pointer = MenuPointer::default();
        assert_eq!(pointer.update(start, size, t, false), start);
        assert_eq!(pointer.update(target, size, t, false), target);

        let half = t + Duration::from_millis(12);
        let end = t + Duration::from_millis(24);
        let mut pointer = MenuPointer::default();
        assert_eq!(pointer.update(start, size, t, true), start);
        let single = pointer.update(target, size, end, true);
        assert!(single.0 > start.0 && single.0 < target.0);

        let mut pointer = MenuPointer::default();
        pointer.update(start, size, t, true);
        pointer.update(target, size, half, true);
        let split = pointer.update(target, size, end, true);
        assert!((single.0 - split.0).abs() < 0.001);
        assert_eq!(pointer.update(target, size, end, false), target);
    }

    #[test]
    fn leaving_or_reentering_the_client_never_trails() {
        let t = Instant::now();
        let size = [1024, 768];
        let mut pointer = MenuPointer::default();
        pointer.update((700.0, 40.0), size, t, true);
        assert_eq!(
            pointer.update((1024.0, 40.0), size, t, true),
            (1024.0, 40.0)
        );
        assert_eq!(pointer.update((700.0, 40.0), size, t, true), (700.0, 40.0));
        assert_eq!(
            pointer.update((450.0, 45.0), [800, 600], t, true),
            (450.0, 45.0)
        );
    }
}

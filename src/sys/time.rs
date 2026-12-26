use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn local_time() -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let time = libc::time_t::try_from(since.as_secs()).unwrap_or_default();
    // SAFETY: a zeroed tm is valid (its pointer null); localtime_r reads
    // `time` and writes only `tm`, both alive for the call.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&raw const time, &raw mut tm);
        tm
    };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}.{:03}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        since.subsec_millis()
    )
}

#[derive(Default)]
pub struct Steps(Vec<(&'static str, Duration)>);

impl Steps {
    pub fn add(&mut self, name: &'static str, took: Duration) {
        self.0.push((name, took));
    }

    pub fn time<T>(&mut self, name: &'static str, step: impl FnOnce() -> T) -> T {
        let (result, took) = timed(step);
        self.add(name, took);
        result
    }

    pub fn time_more<T>(&mut self, name: &'static str, step: impl FnOnce() -> T) -> T {
        let (result, took) = timed(step);
        self.sum(name, took);
        result
    }

    pub fn sum(&mut self, name: &'static str, took: Duration) {
        match self.0.iter_mut().find(|(other, _)| *other == name) {
            Some((_, total)) => *total += took,
            None => self.add(name, took),
        }
    }

    pub fn took(&self, name: &str) -> Duration {
        (self.0.iter())
            .filter(|(other, _)| *other == name)
            .map(|&(_, took)| took)
            .sum()
    }

    /// `response=106ms silence=48ms decode=58ms`: `total` names the first.
    pub fn measures(&self, total: &str) -> String {
        let ms = |d: Duration| format!("{:.0}", d.as_secs_f64() * 1000.0);
        let sum = self.0.iter().map(|&(_, took)| took).sum();
        let steps = (self.0.iter())
            .map(|&(name, took)| (name, ms(took)))
            .filter(|(_, took)| took != "0");
        std::iter::once((total, ms(sum)))
            .chain(steps)
            .map(|(name, took)| format!("{name}={took}ms"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn timed<T>(step: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let result = step();
    (result, started.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn local_time_is_a_timestamp() {
        let time = local_time();
        assert_eq!(time.len(), 19, "{time}");
        assert!(time.starts_with("20"), "{time}");
        assert_eq!(
            (time.as_bytes()[8], time.as_bytes()[15]),
            (b'-', b'.'),
            "{time}"
        );
    }

    #[test]
    fn steps_add_up() {
        let mut steps = Steps::default();
        steps.add("silence", 400 * MS);
        steps.add("decode", 54 * MS);
        assert_eq!(
            steps.measures("response"),
            "response=454ms silence=400ms decode=54ms"
        );
        assert_eq!(Steps::default().measures("took"), "took=0ms");
    }
}

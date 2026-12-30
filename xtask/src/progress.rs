use std::process::ExitCode;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);
/// columns that cover cargo's progress bar
const BAR: usize = 110;

pub struct Steps {
    total: usize,
    begun: usize,
    since: Instant,
}

pub fn counted(count: u64, unit: &str) -> String {
    match count {
        1 => format!("1 {unit}"),
        _ => format!("{count} {unit}s"),
    }
}

pub fn time_taken(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    match (hours, minutes) {
        (0, 0) => counted(seconds, "second"),
        (0, _) => counted(minutes, "minute"),
        (_, 0) => counted(hours, "hour"),
        _ => format!("{} {}", counted(hours, "hour"), counted(minutes, "minute")),
    }
}

fn while_running<T>(every: Duration, say: impl Fn(u64) + Send, work: impl FnOnce() -> T) -> T {
    let (finished, waiting) = channel::<()>();
    let since = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while waiting.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                say(since.elapsed().as_secs());
            }
        });
        let done = work();
        drop(finished);
        done
    })
}

impl Steps {
    pub fn new(total: usize) -> Steps {
        Steps { total, begun: 0, since: Instant::now() }
    }

    pub fn step(&mut self, what: &str, work: impl FnOnce() -> Result<(), ExitCode>) -> Result<(), ExitCode> {
        self.begun += 1;
        let place = format!("Step {} of {}", self.begun, self.total);
        eprintln!("\n{place}: {what}");
        let since = Instant::now();
        let done = while_running(EVERY, |seconds| eprintln!("\r{:<BAR$}", format!("{place}: {what}, {} so far", time_taken(seconds))), work);
        let taken = time_taken(since.elapsed().as_secs());
        match done {
            Ok(()) => eprintln!("{place} finished in {taken}"),
            Err(_) => eprintln!("{place} failed after {taken}: {what}"),
        }
        done
    }

    pub fn taken(&self) -> String {
        time_taken(self.since.elapsed().as_secs())
    }
}

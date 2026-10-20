use crate::interp::value::Value;

/// shared mutable ring buffer, enabled by use ring.
#[derive(Debug)]
pub struct RingBuf {
    pub volume: usize,
    pub shape: Option<(usize, usize)>,
    /// fixed-capacity backing storage, logical order starting from head.
    pub slots: Vec<Option<Value>>,
    /// next write position modulo volume.
    pub head: usize,
    /// filled slot count, capped at volume.
    pub len: usize,
}

fn empty_slots(volume: usize) -> Result<Vec<Option<Value>>, String> {
    let mut slots = Vec::new();
    slots.try_reserve_exact(volume).map_err(|_| crate::interp::errors::ring_too_large(volume as u64))?;
    slots.resize(volume, None);
    Ok(slots)
}

impl RingBuf {
    pub fn flat(volume: usize) -> Result<Self, String> {
        Ok(RingBuf { volume, shape: None, slots: empty_slots(volume)?, head: 0, len: 0 })
    }

    pub fn rect(length: usize, width: usize) -> Result<Self, String> {
        let v = length.saturating_mul(width);
        Ok(RingBuf { volume: v, shape: Some((length, width)), slots: empty_slots(v)?, head: 0, len: 0 })
    }

    /// push run with FIFO eviction on overflow.
    pub fn push_run(&mut self, incoming: &[Value]) -> Result<(), String> {
        let n = incoming.len();
        if n > self.volume {
            return Err(format!(
                "ring buffer push of {} items exceeds volume {}, pick a wider buffer or split the run",
                n, self.volume
            ));
        }
        if self.volume == 0 || n == 0 {
            return Ok(());
        }
        for v in incoming {
            self.slots[self.head] = Some(v.clone());
            self.head = (self.head + 1) % self.volume;
            if self.len < self.volume { self.len += 1; }
        }
        Ok(())
    }

    /// cloned chronological snapshot of filled slots.
    pub fn snapshot(&self) -> Vec<Value> {
        if self.len == 0 { return Vec::new(); }
        let start = (self.head + self.volume - self.len) % self.volume;
        (0..self.len).map(|i| self.slots[(start + i) % self.volume].clone().unwrap()).collect()
    }

    /// renders the logical sequence as an array-style display string.
    pub fn display(&self) -> String {
        self.display_on(&mut Vec::new())
    }

    pub(crate) fn display_on(&self, path: &mut Vec<*const ()>) -> String {
        let parts: Vec<String> = self.snapshot().into_iter().map(|v| v.element_on(crate::interp::value::Notation::Plain, path)).collect();
        let shape = match self.shape {
            Some((l, w)) => format!(" [{}x{}]", l, w),
            None => String::new(),
        };
        format!("ring{}({})", shape, parts.join(", "))
    }
}

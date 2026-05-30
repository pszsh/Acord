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

impl RingBuf {
    pub fn flat(volume: usize) -> Self {
        RingBuf { volume, shape: None, slots: vec![None; volume], head: 0, len: 0 }
    }

    pub fn rect(length: usize, width: usize) -> Self {
        let v = length.saturating_mul(width);
        RingBuf { volume: v, shape: Some((length, width)), slots: vec![None; v], head: 0, len: 0 }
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
        let parts: Vec<String> = self.snapshot().into_iter().map(|v| match v {
            Value::Str(s) => format!("\"{}\"", s),
            Value::Void => "null".to_string(),
            other => other.display(),
        }).collect();
        let shape = match self.shape {
            Some((l, w)) => format!(" [{}x{}]", l, w),
            None => String::new(),
        };
        format!("ring{}({})", shape, parts.join(", "))
    }
}

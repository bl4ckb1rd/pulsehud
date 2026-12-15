use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct RingBuffer {
    cap: usize,
    data: VecDeque<f32>,
}

impl RingBuffer {
    pub fn new(cap: usize) -> Self {
        let mut data = VecDeque::with_capacity(cap);
        for _ in 0..cap {
            data.push_back(0.0);
        }
        Self { cap, data }
    }

    pub fn push(&mut self, value: f32) {
        if self.data.len() >= self.cap {
            self.data.pop_front();
        }
        self.data.push_back(value);
    }

    pub fn as_vec(&self) -> Vec<f32> {
        self.data.iter().copied().collect()
    }
}

#[derive(Debug, Default)]
pub struct DirtyRects {
    pub full_repaint: bool,
}

impl DirtyRects {
    pub fn full() -> Self { Self { full_repaint: true } }
    pub fn mark_all(&mut self) { self.full_repaint = true; }
    pub fn clear(&mut self) { self.full_repaint = false; }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct FilterState {
    pub included: Vec<i64>,
    pub excluded: Vec<i64>,
}

impl FilterState {
    pub fn new(included: &[i64], excluded: &[i64]) -> Self {
        Self { included: included.to_vec(), excluded: excluded.to_vec() }
    }
}

#[derive(Default)]
pub(super) struct FilterHistory {
    undo: Vec<FilterState>,
    redo: Vec<FilterState>,
}

impl FilterHistory {
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }

    pub fn record(&mut self, before: FilterState, included: &[i64], excluded: &[i64]) {
        if before == FilterState::new(included, excluded) { return; }
        self.undo.push(before);
        if self.undo.len() > 100 { self.undo.remove(0); }
        self.redo.clear();
    }

    pub fn undo(&mut self, current: FilterState) -> Option<FilterState> {
        let previous = self.undo.pop()?;
        self.redo.push(current);
        Some(previous)
    }

    pub fn redo(&mut self, current: FilterState) -> Option<FilterState> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

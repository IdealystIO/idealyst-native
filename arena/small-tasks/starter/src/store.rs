#[derive(Clone, PartialEq)]
pub struct Todo {
    pub id: u32,
    pub title: &'static str,
}

pub fn initial_todos() -> Vec<Todo> {
    vec![
        Todo {
            id: 1,
            title: "Plan",
        },
        Todo {
            id: 2,
            title: "Review",
        },
    ]
}

#[derive(Default)]
pub struct DeleteDialog {
    pub pending: Option<u32>,
}

impl DeleteDialog {
    pub fn open(&mut self, id: u32) {
        self.pending = Some(id);
    }

    pub fn cancel(&mut self) {}
}

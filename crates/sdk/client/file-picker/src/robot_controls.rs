//! Robot test controls: hand the app files instead of driving the OS
//! picker, which a test can't (a native dialog, a photo library), and drop
//! files on a `FileDropZone` without an OS drag (`file_picker.drop`). Compiled
//! only into robot builds; elsewhere `take` answers nothing and the real
//! picker opens.
//!
//! A test queues answers; each [`FilePicker::pick`](crate::FilePicker::pick)
//! takes the oldest, with no dialog: the files queued (as
//! [`PickedFile`](crate::PickedFile)s read from memory, `path()` `None`, as
//! on web) or a cancel. With nothing queued the real picker opens. Each
//! pick is logged (`file_picker.requests`) so a test can check what the
//! app asked for.

use crate::{PickOutcome, PickRequest};

runtime_vocabulary::robot_select! {
    on: {
        use std::cell::RefCell;
        use std::collections::VecDeque;
        use std::sync::Arc;

        use base64::Engine as _;
        use runtime_core::robot_fn;
        use runtime_vocabulary::robot_fn::register as register_fn;
        use serde::Deserialize;

        use crate::{GivenFile, MediaKind, PickKind, PickedFile};

        /// A queued answer: these files, or a cancel.
        enum Answer {
            Files(Vec<(String, String, Arc<Vec<u8>>)>),
            Cancel,
        }

        runtime_tls::thread_local! {
            static QUEUE: RefCell<VecDeque<Answer>> = const { RefCell::new(VecDeque::new()) };
            static REQUESTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        }

        fn describe(request: &PickRequest) -> String {
            let kind = match &request.kind {
                PickKind::Documents(m) if m.is_empty() => "documents".to_string(),
                PickKind::Documents(m) => format!("documents {}", m.join(",")),
                PickKind::Media(MediaKind::Images) => "media images".into(),
                PickKind::Media(MediaKind::Videos) => "media videos".into(),
                PickKind::Media(MediaKind::ImagesAndVideos) => "media images+videos".into(),
            };
            if request.allow_multiple { format!("{kind} multiple") } else { kind }
        }

        /// The oldest queued answer for this pick, if any.
        pub(crate) fn take(request: &PickRequest) -> Option<PickOutcome> {
            REQUESTS.with(|r| r.borrow_mut().push(describe(request)));
            let answer = QUEUE.with(|q| q.borrow_mut().pop_front())?;
            Some(match answer {
                Answer::Cancel => PickOutcome::Cancelled,
                Answer::Files(files) => PickOutcome::Picked(
                    files
                        .into_iter()
                        .map(|(name, mime, bytes)| PickedFile::given(GivenFile { name, mime, bytes }))
                        .collect(),
                ),
            })
        }

        /// One file a test hands the app.
        #[derive(Deserialize)]
        struct QueuedFile {
            name: String,
            mime: Option<String>,
            /// The contents, base64.
            base64: Option<String>,
            /// The contents as text (instead of `base64`).
            text: Option<String>,
        }

        /// Queue the answer to the next pick: `files`, each `{name, mime?,
        /// base64? | text?}` (the mime defaults from the name's extension).
        /// The pick returns them with no dialog. Queued answers are taken in
        /// order, one per pick.
        #[robot_fn(name = "file_picker.queue")]
        fn queue(files: Vec<QueuedFile>) -> Result<usize, String> {
            if files.is_empty() {
                return Err("file_picker.queue: no files (use file_picker.cancel_next for a cancel)".into());
            }
            let out = decode(files)?;
            let n = out.len();
            QUEUE.with(|q| q.borrow_mut().push_back(Answer::Files(out)));
            Ok(n)
        }

        /// Each file's bytes from `base64` or `text`, and its mime from the
        /// name's extension when not given.
        fn decode(files: Vec<QueuedFile>) -> Result<Vec<(String, String, Arc<Vec<u8>>)>, String> {
            let mut out = Vec::with_capacity(files.len());
            for f in files {
                let bytes = match (f.base64, f.text) {
                    (Some(_), Some(_)) => return Err(format!("{}: give `base64` or `text`, not both", f.name)),
                    (Some(b), None) => base64::engine::general_purpose::STANDARD
                        .decode(b.as_bytes())
                        .map_err(|e| format!("{}: base64: {e}", f.name))?,
                    (None, Some(t)) => t.into_bytes(),
                    (None, None) => Vec::new(),
                };
                let mime = f.mime.unwrap_or_else(|| crate::mime::guess_mime(&f.name));
                out.push((f.name, mime, Arc::new(bytes)));
            }
            Ok(out)
        }

        /// Which part of a drag `file_picker.drop` delivers.
        #[cfg(feature = "drop")]
        #[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
        #[serde(rename_all = "snake_case")]
        enum DropPhase {
            /// The drag enters the view (its `active` goes true).
            Enter,
            /// The drag leaves without dropping.
            Leave,
            /// The drag enters, then drops the files: a whole drop.
            Drop,
        }

        /// Drag files onto a view's `on_file_drop` handler (a
        /// `FileDropZone`), as an OS drag over its center would: the view
        /// with `test_id` (or `element_id`), or its nearest ancestor with a
        /// handler. `phase` defaults to `drop`, which delivers `Entered` and
        /// then `Dropped(files)`; `enter` and `leave` deliver that one phase,
        /// so a test can check the zone's `active` state between them.
        /// `files` (needed for `drop`) take `file_picker.queue`'s form, and
        /// the zone's `on_drop` reads them from memory. Answers whether the
        /// view accepted the drag. Works on every backend, including those
        /// with no OS file drag.
        #[cfg(feature = "drop")]
        #[robot_fn(name = "file_picker.drop")]
        fn drop_files(
            test_id: Option<String>,
            element_id: Option<u32>,
            files: Option<Vec<QueuedFile>>,
            phase: Option<DropPhase>,
        ) -> Result<bool, String> {
            use runtime_shared::{DroppedFile, FileDropPhase};
            use runtime_vocabulary::robot::{ElementId, Query, Robot};

            let query = match (test_id, element_id) {
                (Some(t), None) => Query::TestId(t),
                (None, Some(id)) => Query::Id(ElementId(id)),
                _ => return Err("file_picker.drop: give `test_id` or `element_id`".into()),
            };
            let robot = Robot::new();
            let element = robot.find(query).ok_or("file_picker.drop: no such element")?;
            let deliver = |phase: FileDropPhase| {
                robot.file_drop(&element, phase).map_err(|e| format!("file_picker.drop: {e}"))
            };
            match phase.unwrap_or(DropPhase::Drop) {
                DropPhase::Enter => Ok(deliver(FileDropPhase::Entered)?.consumed),
                DropPhase::Leave => {
                    deliver(FileDropPhase::Exited)?;
                    Ok(false)
                }
                DropPhase::Drop => {
                    let files = decode(files.unwrap_or_default())?;
                    if files.is_empty() {
                        return Err("file_picker.drop: no files to drop".into());
                    }
                    let accepted = deliver(FileDropPhase::Entered)?.consumed;
                    let dropped = files
                        .into_iter()
                        .map(|(name, mime, bytes)| DroppedFile {
                            size: Some(bytes.len() as u64),
                            path: None,
                            // `FileDropZone` reads a `GivenFile` source from
                            // memory, as it reads a queued pick.
                            source: Some(std::rc::Rc::new(GivenFile { name: name.clone(), mime: mime.clone(), bytes })),
                            name,
                            mime,
                        })
                        .collect();
                    deliver(FileDropPhase::Dropped(dropped))?;
                    Ok(accepted)
                }
            }
        }

        /// The next pick is cancelled, as if the user dismissed the picker.
        #[robot_fn(name = "file_picker.cancel_next")]
        fn cancel_next() {
            QUEUE.with(|q| q.borrow_mut().push_back(Answer::Cancel));
        }

        /// The picks the app made since the last `file_picker.clear`, oldest
        /// first, described as `documents application/pdf`,
        /// `media images multiple`, ….
        #[robot_fn(name = "file_picker.requests")]
        fn requests() -> Vec<String> {
            REQUESTS.with(|r| r.borrow().clone())
        }

        /// Drop the queued answers and the request log.
        #[robot_fn(name = "file_picker.clear")]
        fn clear() {
            QUEUE.with(|q| q.borrow_mut().clear());
            REQUESTS.with(|r| r.borrow_mut().clear());
        }

        pub(crate) fn register() {
            register_fn(queue::robot());
            register_fn(cancel_next::robot());
            register_fn(requests::robot());
            register_fn(clear::robot());
            #[cfg(feature = "drop")]
            register_fn(drop_files::robot());
        }
    }
    off: {
        pub(crate) fn take(_request: &PickRequest) -> Option<PickOutcome> {
            None
        }
        pub(crate) fn register() {}
    }
}

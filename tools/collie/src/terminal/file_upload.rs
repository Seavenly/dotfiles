use crate::{State, command_ui::navigation};
use collie::{backend::Target, worker::Command};
use rune::{FileDialogOptions, FileHandle, Tx};
use tokio::sync::oneshot;

use super::{TerminalVisit, input_target};

#[derive(Default)]
pub(crate) struct Upload {
    target: Option<Target>,
    pending: Option<oneshot::Receiver<Result<(), String>>>,
}

pub(super) fn pending_for(s: &State, target: &Target) -> bool {
    s.file_upload.target.as_ref() == Some(target)
}

pub(crate) fn uploading(s: &State) -> bool {
    s.file_upload.pending.is_some()
}

pub(crate) fn pick(s: &mut State, tx: &mut Tx) {
    if uploading(s) {
        navigation::set_feedback(s, "A file is already being uploaded to Rex.".into(), tx);
        return;
    }
    let Some(target) = input_target(s) else {
        return;
    };
    let visit = TerminalVisit::capture(s, target.clone());
    tx.pick_file(
        FileDialogOptions::new(),
        move |s: &mut State, result, tx| {
            if !visit.current(s) || uploading(s) {
                return;
            }
            let file = match result {
                Ok(Some(file)) => file,
                Ok(None) => return,
                Err(error) => {
                    navigation::set_feedback(
                        s,
                        format!("Could not open the file picker. {error}"),
                        tx,
                    );
                    return;
                }
            };
            upload(s, target, file, tx);
        },
    );
}

pub(super) fn upload(s: &mut State, target: Target, file: FileHandle, tx: &mut Tx) -> bool {
    let (reply, pending) = oneshot::channel();
    if !s.send(Command::UploadFile {
        target: target.clone(),
        selection: s.snapshot.selection_ack,
        file,
        reply,
    }) {
        return false;
    }
    s.file_upload.target = Some(target);
    s.file_upload.pending = Some(pending);
    tx.focus_when_shown("terminal", false);
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = &mut s.file_upload.pending else {
        return false;
    };
    let result = match pending.try_recv() {
        Ok(result) => result,
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(oneshot::error::TryRecvError::Closed) => {
            Err("The upload stopped before Rex confirmed the file.".into())
        }
    };
    s.file_upload.target = None;
    s.file_upload.pending = None;
    let message = match result {
        Ok(()) => "File uploaded. Rex pasted its path into the terminal.".into(),
        Err(error) => format!("Could not attach the file. {error}"),
    };
    navigation::set_feedback(s, message, tx);
    true
}

#[test]
fn upload_blocks_only_its_own_composer_until_acknowledged() {
    use super::composer::attaching;
    let mut rt = rune::Runtime::new(
        crate::init(),
        |_, _| rune::el(),
        (390., 680.),
        rune::Env::new(true, 1.),
    );
    let target = Target {
        session: "test".into(),
        block: "block".into(),
    };
    let other = Target {
        session: "other".into(),
        ..target.clone()
    };
    rt.update(|s, tx| {
        let (reply, pending) = oneshot::channel();
        s.file_upload.target = Some(target.clone());
        s.file_upload.pending = Some(pending);
        assert!(attaching(s, &target));
        assert!(!attaching(s, &other));
        reply.send(Ok(())).unwrap();
        assert!(poll(s, tx));
        assert!(!attaching(s, &target));
    });
}

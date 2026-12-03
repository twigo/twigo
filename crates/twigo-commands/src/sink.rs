use std::marker::PhantomData;

use twigo_ipc::{Frame, Message};

/// What a transport sends a command's frames through, which it drops to end
/// the command's channel. It keeps what [`Sink`] says.
pub type Outbox = Box<dyn FnMut(Frame) -> bool + Send>;

/// Where a command's messages go to its page.
///
/// The core sends through a sink where it can neither wait nor be called
/// again: under its locks, as `Approvals::follow` does, and on the OS's
/// keyboard thread. So a sink, and the [`Outbox`] under it, never blocks,
/// never calls into the core and never ends a page. A send answers whether
/// the page still takes messages; once it does not, the core sends no more.
pub struct Sink<M> {
    command: &'static str,
    outbox: Option<Outbox>,
    message: PhantomData<fn(M)>,
}

impl<M: Message> Sink<M> {
    pub(crate) fn new(command: &'static str, outbox: Outbox) -> Self {
        Self {
            command,
            outbox: Some(outbox),
            message: PhantomData,
        }
    }

    /// The sink of a command with no channel.
    pub(crate) fn none(command: &'static str) -> Self {
        Self {
            command,
            outbox: None,
            message: PhantomData,
        }
    }

    pub fn send(&mut self, message: M) -> bool {
        let Some(outbox) = &mut self.outbox else {
            return false;
        };
        match message.frame() {
            Ok(frame) => outbox(frame),
            Err(error) => {
                tracing::debug!(command = self.command, %error, "could not frame a message");
                false
            }
        }
    }
}

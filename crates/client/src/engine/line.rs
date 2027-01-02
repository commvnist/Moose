//! The line and the rest of the engine ([`crate::line`]).

use crate::line::{LineSaid, LineSeat};
use crate::*;

impl Engine {
    /// Fetches what a line needs from now on, or stops. For the engine of the
    /// account (space 0) alone. Off until it is said.
    pub fn use_line(&mut self, on: bool) {
        self.line.set_on(on);
        self.pump();
    }

    /// The first frame of a line, or the one that keeps one open after
    /// [`LineSaid::Old`] or as its hour ends; `None` until there is a pass.
    /// A line that dropped is opened again with the same.
    pub fn line_frame(&mut self) -> Option<Vec<u8>> {
        self.line.frame(&self.session, self.out.clock)
    }

    /// The frames that open `seats` on the line, once it is open.
    pub fn open_on_line(&mut self, seats: &[LineSeat<'_>]) -> Vec<Vec<u8>> {
        self.line.open(self.session.server_name(), seats)
    }

    /// What `frame` of the line says. After an error the line is to be closed.
    pub fn line_said(&mut self, frame: &[u8]) -> Result<LineSaid, ClientError> {
        let said = self.line.said(self.session.server_name(), frame);
        self.pump();
        said
    }

    /// The line is gone.
    pub fn line_lost(&mut self) {
        self.line.lost();
    }

    /// Pays for a text in a conversation that takes `count` tokens; `None` where
    /// fewer are held.
    pub fn pay_on_line(&mut self, count: usize) -> Option<pb::TokenPayment> {
        self.line.pay(&self.session, self.out.clock, count)
    }

    pub(crate) fn line_tick(&mut self) {
        self.line.tick(&self.session, self.out.clock, &mut self.out);
    }

    pub(crate) fn line_wakeup(&self) -> Option<u64> {
        self.line.wakeup(&self.session, self.out.clock)
    }

    /// The server says by which `number` it ended the passes of before.
    pub(crate) fn lines_ended(&mut self, number: u64) {
        if number == 0 {
            return;
        }
        if self.line.told(number, self.server_now()) {
            self.out.tell(Event::Notice(Notice::TrackingSenders));
        }
        self.device.carry_lines_ended(self.line.ended());
    }

    /// Another member's message, stored at `stored`, names the number they were
    /// told.
    pub(crate) fn lines_ended_heard(&mut self, number: Option<u64>, stored: u64) {
        let now = self.server_now();
        if number.is_some_and(|number| self.line.heard(number, stored, now)) {
            self.out.tell(Event::Notice(Notice::TrackingSenders));
        }
    }

    pub(crate) fn line_answered(&mut self, reply: Reply) -> Result<(), ClientError> {
        let Reply::SendTokens(answer) = reply else {
            return Err(ClientError::Malformed);
        };
        self.lines_ended(answer.ended);
        let Ok(key) = <[u8; 32]>::try_from(answer.key.as_slice()) else {
            self.line.refused(self.out.clock);
            return Ok(());
        };
        // Everybody compares it in what this device sends from now on.
        self.outbox.token_key_given(key);
        self.device.carry_token_key(key);
        self.line.came(&self.session, self.out.clock, &key, answer);
        Ok(())
    }

    pub(crate) fn line_refused(&mut self) {
        self.line.refused(self.out.clock);
    }
}

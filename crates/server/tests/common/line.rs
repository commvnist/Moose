//! A line (`/v1/line`), which says no account: a [`Client`] that shows a pass.

use super::tokens::{Class, asked_tokens, payment};
use super::*;

/// What a line gives to sign.
pub type Challenge = (Vec<u8>, String);

/// A pass for a line, as `client`'s account is given one.
pub async fn line_pass(client: &mut Client) -> Result<pb::TokenPayment, pb::Error> {
    let (answer, tokens) = asked_tokens(client, &[(Class::Line, 0, 1)]).await?;
    if tokens[0].is_empty() {
        return Err(pb::Error {
            code: ErrorCode::RateLimited.into(),
            ..Default::default()
        });
    }
    Ok(payment(&answer, &tokens[0]))
}

/// What `device` signs to open `space` as `member`.
pub fn opened_by(
    (challenge, server_name): &Challenge,
    space: u64,
    member: &PublicKey,
    device: &SigningKey,
) -> pb::OpenedBy {
    let says = pb::LineSpace {
        challenge: challenge.clone(),
        server_name: server_name.clone(),
        space,
        member: member.to_vec(),
    };
    pb::OpenedBy {
        space,
        member: member.to_vec(),
        device_key: device.public().to_vec(),
        signature: Some(device.sign(Purpose::LineSpace, says.encode_to_vec())),
    }
}

impl Client {
    /// A connection to `/v1/line` that showed nothing yet.
    pub async fn line_with(server: &TestServer, headers: &[(&'static str, &str)]) -> Self {
        Client::connect(server, "/v1/line", headers).await
    }

    /// Shows `pass`, on a new line or one that is open.
    pub async fn show(&mut self, pass: pb::TokenPayment) -> Result<Challenge, pb::Error> {
        let open = pb::OpenLine { pass: Some(pass) };
        let space = std::mem::take(&mut self.space);
        let shown = self.ask(Request::OpenLine(open)).await;
        self.space = space;
        match shown? {
            Reply::LineOpen(open) => Ok((open.challenge, open.server_name)),
            other => panic!("unexpected reply {other:?}"),
        }
    }

    /// A line opened with a new pass that `by` is given.
    pub async fn line(server: &TestServer, by: &mut Client) -> (Self, Challenge) {
        let pass = line_pass(by).await.unwrap();
        let mut line = Client::line_with(server, &[]).await;
        let challenge = line.show(pass).await.unwrap();
        (line, challenge)
    }

    /// Opens `spaces` on this line, which reaches the last of them from now on.
    pub async fn open_on_line(
        &mut self,
        spaces: Vec<pb::OpenedBy>,
    ) -> Result<Vec<Result<pb::Ready, pb::Error>>, pb::Error> {
        use pb::space_opened::Result as Opening;
        let last = spaces.last().map_or(0, |s| s.space);
        self.space = 0;
        let reply = self.ask(Request::OpenSpaces(pb::OpenSpaces { spaces }));
        let Reply::SpacesOpened(opened) = reply.await? else {
            panic!("expected what became of each space");
        };
        self.space = last;
        let each = opened.spaces.into_iter().map(|s| match s.result.unwrap() {
            Opening::Ready(ready) => Ok(ready),
            Opening::Error(e) => Err(e),
        });
        Ok(each.collect())
    }

    /// The next a line says of itself or of a space, and of which; events that
    /// come before it are kept.
    pub async fn line_says(&mut self) -> (u64, Frame) {
        if !self.line_said.is_empty() {
            return self.line_said.remove(0);
        }
        let next = async {
            loop {
                match self.frame().await {
                    Frame::Event(e) => self.events.push(e),
                    said => return (*self.frame_spaces.last().unwrap(), said),
                }
            }
        };
        let within = Duration::from_secs(20);
        let said = tokio::time::timeout(within, next).await;
        said.expect("the line says something")
    }
}

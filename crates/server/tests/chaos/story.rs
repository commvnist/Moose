//! What happens in a story: steps drawn by a seed, each of which finds for
//! itself who and what it is about, so that any part of them is a story too.

use std::time::Duration;

use moose_client::{ThreadRef, rich};
use moose_core::community::{Channel, Community, EVERYONE};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, community_entry::Change, content::Kind};

use super::breaker::Breaker;
use super::device::Cut;
use super::world::World;

/// Numbers drawn from a seed (splitmix64).
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.roll() % n
    }
}

/// What a step does, and how often of all.
pub const ACTS: &[(&str, u64)] = &[
    ("say", 30),
    ("reply", 5),
    ("edit", 7),
    ("react", 7),
    ("delete", 5),
    ("thread", 4),
    ("file", 3),
    ("pin", 2),
    ("burst", 3),
    ("channel", 2),
    ("nochannel", 1),
    ("close", 4),
    ("open", 2),
    ("mute", 2),
    ("role", 2),
    ("roles", 3),
    ("nick", 2),
    ("rename", 1),
    ("kick", 2),
    ("ban", 1),
    ("unban", 1),
    ("leave", 2),
    ("join", 5),
    ("talk", 3),
    ("add", 2),
    ("device", 2),
    ("nodevice", 2),
    ("newkeys", 1),
    ("loseall", 1),
    ("call", 3),
    ("nocall", 2),
    ("away", 5),
    ("back", 7),
    ("crash", 5),
    ("older", 1),
    ("before", 5),
    ("after", 6),
    ("slow", 4),
    ("days", 1),
    ("kill", 2),
    ("stop", 1),
    ("nodb", 2),
    ("apart", 2),
    ("move", 3),
    ("gone", 1),
    ("split", 1),
    ("backup", 3),
    ("restore", 2),
    ("break", 1),
    ("eject", 1),
    // Only where a story names it.
    ("foul", 0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub act: &'static str,
    pub a: u64,
    pub b: u64,
    pub c: u64,
    /// How long until the next (ms).
    pub wait: u64,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}:{}:{}:{}",
            self.act, self.a, self.b, self.c, self.wait
        )
    }
}

pub fn draw(seed: u64, steps: usize) -> Vec<Step> {
    let mut dice = Dice(seed);
    let all: u64 = ACTS.iter().map(|(_, often)| often).sum();
    (0..steps)
        .map(|_| {
            let mut at = dice.below(all);
            let act = ACTS.iter().find(|(_, often)| {
                let here = at < *often;
                at = at.wrapping_sub(*often);
                here
            });
            const WAITS: [u64; 8] = [0, 0, 5, 50, 300, 1_000, 4_000, 20_000];
            Step {
                act: act.unwrap().0,
                a: dice.below(1000),
                b: dice.below(1000),
                c: dice.below(1000),
                wait: WAITS[dice.below(8) as usize],
            }
        })
        .collect()
}

/// A story as [`Step`]'s text says it, with spaces between the steps.
pub fn read(text: &str) -> Vec<Step> {
    text.split_whitespace()
        .map(|step| {
            let parts: Vec<&str> = step.split(':').collect();
            let number = |i: usize| parts[i].parse().unwrap();
            let act = ACTS.iter().find(|(name, _)| *name == parts[0]);
            Step {
                act: act.unwrap_or_else(|| panic!("no act {}", parts[0])).0,
                a: number(1),
                b: number(2),
                c: number(3),
                wait: number(4),
            }
        })
        .collect()
}

fn pick<T: Clone>(from: &[T], by: u64) -> Option<T> {
    from.get((by as usize).checked_rem(from.len())?).cloned()
}

fn overwrite(
    channel: u64,
    subject: pb::set_overwrite::Subject,
    allow: Permissions,
    deny: Permissions,
) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(subject),
        allow: allow.0,
        deny: deny.0,
    })
}

const NOTHING: Permissions = Permissions(0);
const MAX_CHANNELS: usize = 5;
const MAX_DEVICES: usize = 9;

impl World {
    /// The devices in use now.
    fn here(&self) -> Vec<usize> {
        (0..self.devices.len())
            .filter(|&d| !self.devices[d].away)
            .collect()
    }

    fn view(&self, device: usize, place: usize) -> Option<&Community> {
        let seat = &self.devices[device].seats[self.devices[device].seat_of(place)?];
        seat.is_member().then(|| seat.engine.community())?
    }

    fn me(&self, device: usize) -> PublicKey {
        self.people[self.devices[device].person].identity.public()
    }

    /// A place `device` is in, the community most often.
    fn a_place(&self, device: usize, by: u64) -> Option<usize> {
        let seats = &self.devices[device].seats;
        let all: Vec<usize> = seats
            .iter()
            .filter(|s| s.is_member())
            .filter_map(|s| s.place)
            .filter(|&p| !self.places[p].gone)
            .collect();
        if all.contains(&0) && by % 5 < 3 {
            return Some(0);
        }
        pick(&all, by / 5)
    }

    /// Who writes where: a device, a place it is in and a channel there it
    /// may write in.
    fn writer(&self, step: &Step) -> Option<(usize, usize, u64)> {
        let device = pick(&self.here(), step.a)?;
        let place = self.a_place(device, step.b)?;
        let community = self.view(device, place)?;
        let (me, now) = (self.me(device), super::clock::now_ms() / 1000);
        let need = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);
        let engine = &self.devices[device].seats[self.devices[device].seat_of(place)?].engine;
        let channels: Vec<u64> = engine
            .text_channels()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|&id| community.channel_permissions(&me, id, now).contains(need))
            .collect();
        Some((device, place, pick(&channels, step.b / 7)?))
    }

    /// A text `device` shows in `channel`, one of its own if `own`.
    fn a_text(
        &self,
        device: usize,
        place: usize,
        channel: u64,
        own: bool,
        by: u64,
    ) -> Option<super::device::Row> {
        let seat = &self.devices[device].seats[self.devices[device].seat_of(place)?];
        let me = self.me(device);
        let mut texts: Vec<_> = seat
            .rows
            .iter()
            .filter(|((c, _), row)| {
                *c == channel
                    && row.kind == rich::Kind::Text
                    && (row.thread.is_none() || by.is_multiple_of(2))
                    && (!own || row.sender == me)
                    && !seat.gone.contains(&(channel, row.id))
            })
            .map(|(_, row)| row.clone())
            .collect();
        texts.sort_by_key(|row| std::cmp::Reverse(row.id));
        texts.truncate(12);
        pick(&texts, by)
    }

    /// A device of someone who may do what a moderator does. The first
    /// person owns the community.
    fn moderator(&self, step: &Step) -> Option<usize> {
        let able = |&d: &usize| {
            let me = self.me(d);
            self.view(d, 0).is_some_and(|c| {
                c.base_permissions(&me).contains(Permissions::ADMINISTRATOR) || c.owner == me
            })
        };
        let all: Vec<usize> = self.here().into_iter().filter(able).collect();
        pick(&all, step.a)
    }

    fn text_channels(&self, device: usize) -> Vec<(u64, Channel)> {
        let Some(c) = self.view(device, 0) else {
            return Vec::new();
        };
        let ids = self.devices[device].seats[self.devices[device].seat_of(0).unwrap()]
            .engine
            .text_channels();
        ids.into_iter()
            .filter_map(|(id, _)| Some((id, c.channels.get(&id)?.clone())))
            .collect()
    }

    /// A member of the community other than its owner.
    fn someone(&self, device: usize, by: u64) -> Option<PublicKey> {
        let c = self.view(device, 0)?;
        let others: Vec<PublicKey> = c
            .members
            .keys()
            .filter(|m| **m != c.owner)
            .copied()
            .collect();
        pick(&others, by)
    }

    fn next_text(&self) -> String {
        format!("text {}", self.sent.len() + 1)
    }

    pub async fn take(&mut self, step: &Step) {
        if self.act(step).await.is_none() {
            // Nobody and nothing to do it with.
            self.tell(format!("({step})"));
        }
        self.run(step.wait).await;
    }

    async fn act(&mut self, step: &Step) -> Option<()> {
        let Step { a, b, c, .. } = *step;
        let member = |m: PublicKey| pb::set_overwrite::Subject::Member(m.to_vec());
        match step.act {
            "say" | "reply" | "thread" | "burst" => {
                let (device, place, channel) = self.writer(step)?;
                let mut thread = None;
                let mut text = pb::Text::default();
                match step.act {
                    "reply" => {
                        let to = self.a_text(device, place, channel, false, c | 1)?;
                        let seat =
                            &self.devices[device].seats[self.devices[device].seat_of(place)?];
                        text.reply_to = to.id.to_be_bytes().to_vec();
                        text.reply_ref = super::world::reference_of(seat, channel, to.id).to_vec();
                    }
                    "thread" => {
                        let root = self.a_text(device, place, channel, false, c | 1)?;
                        thread = Some(ThreadRef {
                            id: root.id,
                            hash: root.hash,
                        });
                    }
                    _ => {}
                }
                for _ in 0..if step.act == "burst" { 4 + c % 5 } else { 1 } {
                    let body = self.next_text();
                    self.tell(format!(
                        "{} says {body:?} in {place} {channel} ({step})",
                        self.devices[device].name
                    ));
                    self.say(
                        device,
                        place,
                        channel,
                        Kind::Text(pb::Text {
                            body,
                            ..text.clone()
                        }),
                        thread,
                    );
                }
            }
            "file" => {
                let (device, place, channel) = self.writer(step)?;
                let text = format!("file {}", self.sent.len() + 1);
                self.tell(format!(
                    "{} sends a file in {place} {channel} ({step})",
                    self.devices[device].name
                ));
                self.attach(device, place, channel, text);
            }
            "edit" | "react" => {
                let (device, place, channel) = self.writer(step)?;
                let edits = step.act == "edit";
                let row = self.a_text(device, place, channel, edits, c)?;
                let seat = &self.devices[device].seats[self.devices[device].seat_of(place)?];
                let target_ref = super::world::reference_of(seat, channel, row.id).to_vec();
                self.tell(format!(
                    "{} {}s {} {:?} in {place} {channel} ({step})",
                    self.devices[device].name, step.act, row.id, row.text
                ));
                let content = if edits {
                    let body = format!("{} again", self.next_text());
                    Kind::Edit(pb::Edit {
                        target: row.id,
                        body,
                        target_ref,
                        ..Default::default()
                    })
                } else {
                    let emoji = ["👍", "🎉", "👀"][(c / 12 % 3) as usize].to_owned();
                    Kind::Reaction(pb::Reaction {
                        target: row.id,
                        emoji,
                        target_ref,
                        remove: c / 36 % 4 == 0,
                        ..Default::default()
                    })
                };
                self.say(device, place, channel, content, row.thread);
            }
            "delete" => {
                let (device, place, channel) = self.writer(step)?;
                let moderator =
                    place == 0 && c % 3 == 0 && self.moderator(&Step { a: 0, ..*step }).is_some();
                if moderator {
                    let device = self.moderator(step)?;
                    let row = self.a_text(device, place, channel, false, c)?;
                    self.tell(format!(
                        "{} takes {} {:?} away in {channel} ({step})",
                        self.devices[device].name, row.id, row.text
                    ));
                    let message_id = row.id.to_be_bytes().to_vec();
                    self.change(
                        device,
                        0,
                        Change::DeleteMessage(pb::DeleteMessage {
                            channel,
                            message_id,
                        }),
                    );
                } else {
                    let row = self.a_text(device, place, channel, true, c)?;
                    self.tell(format!(
                        "{} deletes {} {:?} in {place} {channel} ({step})",
                        self.devices[device].name, row.id, row.text
                    ));
                    self.delete(device, place, channel, &row);
                }
            }
            "pin" => {
                let (device, place, channel) = self.writer(step)?;
                let device = if place == 0 {
                    self.moderator(step)?
                } else {
                    device
                };
                let row = self.a_text(device, place, channel, false, c | 1)?;
                let seat = self.devices[device].seat_of(place)?;
                self.tell(format!(
                    "{} pins {} in {place} {channel} ({step})",
                    self.devices[device].name, row.id
                ));
                let pins = vec![ThreadRef {
                    id: row.id,
                    hash: row.hash,
                }];
                self.devices[device].seats[seat].engine.set_pins(
                    channel,
                    pins,
                    super::clock::now_ms(),
                );
            }
            "channel" | "nochannel" | "close" | "open" | "mute" | "role" | "roles" | "rename"
            | "kick" | "ban" | "unban" => {
                let device = self.moderator(step)?;
                let channels = self.text_channels(device);
                let change = match step.act {
                    "channel" if channels.len() < MAX_CHANNELS => {
                        Change::CreateChannel(pb::CreateChannel {
                            name: format!("room{}", 10 + b),
                            ..Default::default()
                        })
                    }
                    "nochannel" if channels.len() > 2 => Change::DeleteChannel(pb::DeleteChannel {
                        channel: pick(&channels, b)?.0,
                    }),
                    // Closed to all but who is let in, or to one person.
                    "close" => {
                        let (channel, _) = pick(&channels, b)?;
                        match c % 3 {
                            0 => overwrite(
                                channel,
                                pb::set_overwrite::Subject::Role(EVERYONE),
                                NOTHING,
                                Permissions::VIEW_CHANNEL,
                            ),
                            1 => overwrite(
                                channel,
                                member(self.someone(device, c / 3)?),
                                NOTHING,
                                Permissions::VIEW_CHANNEL,
                            ),
                            _ => overwrite(
                                channel,
                                member(self.someone(device, c / 3)?),
                                Permissions::VIEW_CHANNEL,
                                NOTHING,
                            ),
                        }
                    }
                    "open" => {
                        let (channel, _) = pick(&channels, b)?;
                        overwrite(
                            channel,
                            pb::set_overwrite::Subject::Role(EVERYONE),
                            NOTHING,
                            NOTHING,
                        )
                    }
                    "mute" => {
                        let (channel, _) = pick(&channels, b)?;
                        let deny = if c % 2 == 0 {
                            Permissions::SEND_MESSAGES
                        } else {
                            Permissions::READ_MESSAGE_HISTORY
                        };
                        overwrite(channel, member(self.someone(device, c / 2)?), NOTHING, deny)
                    }
                    "role" => {
                        let permissions = if c % 2 == 0 {
                            Permissions::ADMINISTRATOR
                        } else {
                            Permissions::MANAGE_MESSAGES
                        };
                        Change::CreateRole(pb::CreateRole {
                            name: format!("role{b}"),
                            permissions: permissions.0,
                            ..Default::default()
                        })
                    }
                    "roles" => {
                        let roles: Vec<u64> = self
                            .view(device, 0)?
                            .roles
                            .keys()
                            .filter(|r| **r != EVERYONE)
                            .copied()
                            .collect();
                        let who = self.someone(device, b)?;
                        let roles = if c % 3 == 0 {
                            vec![]
                        } else {
                            vec![pick(&roles, c / 3)?]
                        };
                        Change::SetMemberRoles(pb::SetMemberRoles {
                            member: who.to_vec(),
                            roles,
                        })
                    }
                    "rename" => Change::SetCommunity(pb::SetCommunity {
                        name: Some(format!("House {b}")),
                        ..Default::default()
                    }),
                    "kick" => Change::Kick(pb::Kick {
                        member: self.someone(device, b)?.to_vec(),
                        ..Default::default()
                    }),
                    "ban" => Change::Ban(pb::Ban {
                        member: self.someone(device, b)?.to_vec(),
                        ..Default::default()
                    }),
                    "unban" => {
                        let banned: Vec<PublicKey> =
                            self.view(device, 0)?.bans.keys().copied().collect();
                        Change::Unban(pb::Unban {
                            member: pick(&banned, b)?.to_vec(),
                        })
                    }
                    _ => return None,
                };
                self.tell(format!(
                    "{} does {} ({step})",
                    self.devices[device].name,
                    short(&change)
                ));
                self.change(device, 0, change);
            }
            "nick" => {
                let device = pick(&self.here(), a)?;
                self.view(device, 0)?;
                let member = self.me(device).to_vec();
                self.tell(format!(
                    "{} takes a nickname ({step})",
                    self.devices[device].name
                ));
                self.change(
                    device,
                    0,
                    Change::SetNickname(pb::SetNickname {
                        member,
                        nickname: format!("nick{b}"),
                        ..Default::default()
                    }),
                );
            }
            "leave" => {
                let device = pick(&self.here(), a)?;
                let place = self.a_place(device, b)?;
                if self.view(device, place)?.owner == self.me(device) {
                    return None;
                }
                self.tell(format!(
                    "{} leaves {place} ({step})",
                    self.devices[device].name
                ));
                self.change(device, place, Change::Leave(pb::Leave {}));
            }
            "join" => {
                let device = pick(&self.here(), a)?;
                let out: Vec<usize> = (0..self.places.len())
                    .filter(|&p| {
                        self.devices[device].seat_of(p).is_none_or(|s| {
                            let seat = &self.devices[device].seats[s];
                            seat.engine.is_removed()
                                || (!seat.engine.is_member()
                                    && seat
                                        .intent
                                        .as_ref()
                                        .is_none_or(|i| matches!(i, moose_client::Intent::SignIn)))
                        })
                    })
                    .filter(|&p| {
                        p == 0
                            || self.places[p]
                                .codes
                                .contains_key(&self.devices[device].person)
                    })
                    .collect();
                let place = pick(&out, b)?;
                self.tell(format!(
                    "{} joins {place} ({step})",
                    self.devices[device].name
                ));
                let person = self.devices[device].person;
                for d in self.devices_of(person) {
                    if !self.devices[d].away {
                        self.join(d, place);
                    }
                }
            }
            "talk" => {
                if self.places.len() > 4 {
                    return None;
                }
                let device = pick(&self.here(), a)?;
                let me = self.devices[device].person;
                let mut others: Vec<usize> = (0..self.people.len()).filter(|p| *p != me).collect();
                let by = b as usize % others.len();
                others.rotate_left(by);
                others.truncate(if c % 2 == 0 {
                    1
                } else {
                    1 + c as usize % others.len()
                });
                let name = format!("chat{}", self.told.len());
                self.tell(format!(
                    "{} starts {name} with {others:?} ({step})",
                    self.devices[device].name
                ));
                self.start(device, others, name);
            }
            // One more person in a group.
            "add" => {
                let device = pick(&self.here(), a)?;
                let groups: Vec<usize> = (1..self.places.len())
                    .filter(|&p| {
                        self.places[p].kind == pb::SpaceKind::Group
                            && self.view(device, p).is_some()
                    })
                    .collect();
                let place = pick(&groups, b)?;
                let view = self.view(device, place)?;
                let out: Vec<usize> = (0..self.people.len())
                    .filter(|&p| !view.is_member(&self.people[p].identity.public()))
                    .collect();
                let who = pick(&out, c)?;
                let code = format!("place{place}-for-{who}-{}", self.told.len()).into_bytes();
                self.tell(format!(
                    "{} adds {} to {place} ({step})",
                    self.devices[device].name, self.people[who].name
                ));
                let invite = pb::CreateInvite {
                    code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                    invitee: self.people[who].identity.public().to_vec(),
                    max_uses: 1,
                    ..Default::default()
                };
                if self.change(device, place, Change::CreateInvite(invite)) {
                    self.places[place].codes.insert(who, code);
                    for d in self.devices_of(who) {
                        self.join(d, place);
                    }
                }
            }
            "device" => {
                if self.devices.len() >= MAX_DEVICES {
                    return None;
                }
                let device = pick(&self.here(), a)?;
                let person = self.devices[device].person;
                if self.devices_of(person).len() >= 3 {
                    return None;
                }
                let new = self.add_device(person);
                self.tell(format!(
                    "{} gets {} ({step})",
                    self.people[person].name, self.devices[new].name
                ));
            }
            "nodevice" => {
                let device = pick(&(0..self.devices.len()).collect::<Vec<_>>(), a)?;
                let left = self.devices_of(self.devices[device].person);
                if !left.iter().any(|&d| d != device && !self.devices[d].away) {
                    return None;
                }
                self.tell(format!("{} is removed ({step})", self.devices[device].name));
                self.remove_device(device);
            }
            "newkeys" | "loseall" => {
                let device = pick(&self.here(), a)?;
                let person = self.devices[device].person;
                self.tell(format!(
                    "{} {} ({step})",
                    self.people[person].name, step.act
                ));
                self.change_keys(person, (step.act == "newkeys").then_some(device));
            }
            "call" | "nocall" => {
                let device = pick(&self.here(), a)?;
                let place = self.a_place(device, b)?;
                let community = self.view(device, place)?;
                let calls =
                    |c: &Channel| c.kind == moose_core::community::ChannelKind::Voice || place != 0;
                let channel = community
                    .channels
                    .iter()
                    .find(|(_, c)| calls(c))
                    .map(|(id, _)| *id)?;
                self.tell(format!(
                    "{} {} in {place} {channel} ({step})",
                    self.devices[device].name, step.act
                ));
                let seat = self.devices[device].online_at(place)?;
                if step.act == "call" {
                    seat.engine.join_call(channel, "", super::clock::now_ms());
                } else {
                    seat.engine.leave_call(channel, super::clock::now_ms());
                    seat.calls.remove(&channel);
                    seat.keys.remove(&channel);
                }
                self.tell_rooms();
            }
            "away" => {
                let device = pick(&self.here(), a)?;
                self.tell(format!("{} goes away ({step})", self.devices[device].name));
                self.go_away(device);
            }
            "back" => {
                let away: Vec<usize> = (0..self.devices.len())
                    .filter(|&d| self.devices[d].away)
                    .collect();
                let device = pick(&away, a)?;
                self.tell(format!("{} comes back ({step})", self.devices[device].name));
                self.come_back(device);
            }
            "crash" => {
                let device = pick(&(0..self.devices.len()).collect::<Vec<_>>(), a)?;
                self.tell(format!(
                    "{} starts again ({step})",
                    self.devices[device].name
                ));
                self.crash(device, None);
            }
            // Copied now, and put back by a later step.
            "older" => {
                let device = pick(&self.here(), a)?;
                let (number, name) = (
                    self.devices[device].number,
                    self.devices[device].name.clone(),
                );
                if let Some(copy) = self.copies.remove(&number) {
                    self.tell(format!("{name} is put back as it was ({step})"));
                    self.crash(device, Some(copy));
                } else {
                    self.tell(format!("{name} is copied as it is ({step})"));
                    let seats = self.devices[device].seats.iter();
                    let copy = seats
                        .filter_map(|s| Some((s.place, s.disk.clone()?)))
                        .collect();
                    self.copies.insert(number, copy);
                }
            }
            "before" | "after" => {
                let device = pick(&self.here(), a)?;
                let how = if step.act == "before" {
                    Cut::Before
                } else {
                    Cut::After
                };
                let host = b as usize % self.hosts.len();
                self.tell(format!(
                    "{} will lose its connection {how:?} the next ({step})",
                    self.devices[device].name
                ));
                self.cut(device, host, how);
            }
            "slow" => {
                let device = pick(&self.here(), a)?;
                let host = b as usize % self.hosts.len();
                self.tell(format!(
                    "{} has a slow network ({step})",
                    self.devices[device].name
                ));
                self.devices[device].lines[host].slow_until = super::clock::now_ms() + 500 + c * 20;
            }
            "days" => {
                let days = 1 + b % 12;
                // A server that slept a week tells of no takeover any more:
                // both sides then go on (docs/other-servers.md).
                for _ in 0..60 {
                    if !self.takeovers_untold().await {
                        break;
                    }
                    self.run(10_000).await;
                }
                self.tell(format!("{days} days go by ({step})"));
                self.sleep(Duration::from_secs(days * 86_400)).await;
            }
            "kill" | "stop" => {
                let host = b as usize % self.hosts.len();
                self.tell(format!("server {host}: {} ({step})", step.act));
                if step.act == "kill" {
                    self.hosts[host].kill();
                } else {
                    self.hosts[host].stop().await;
                }
                self.run([0, 200, 3_000, 40_000][c as usize % 4]).await;
                self.hosts[host].start().await;
                self.tell(format!("server {host} is back"));
            }
            "nodb" => {
                let host = b as usize % self.hosts.len();
                self.tell(format!("server {host} loses its database ({step})"));
                self.hosts[host].database.set(false);
                self.run([20, 500, 4_000, 15_000][c as usize % 4]).await;
                self.hosts[host].database.set(true);
                self.tell(format!("server {host} has its database again"));
            }
            // The servers can't reach each other.
            "apart" if self.hosts.len() > 1 => {
                self.tell(format!("the servers are apart ({step})"));
                self.join_servers(false);
                self.run([500, 5_000, 30_000, 120_000][c as usize % 4])
                    .await;
                self.join_servers(true);
                self.tell("the servers reach each other again");
            }
            "move" if self.hosts.len() > 1 => {
                let device = pick(&self.here(), a)?;
                let seats = &self.devices[device].seats;
                let all: Vec<usize> = seats
                    .iter()
                    .filter(|s| s.is_member())
                    .filter_map(|s| s.place)
                    .filter(|&p| p != 0 && !self.places[p].gone)
                    .collect();
                let place = pick(&all, b)?;
                let seat = self.devices[device].online_at(place)?;
                let (from, _) = seat.hub();
                self.tell(format!(
                    "{} moves {place} from {from} ({step})",
                    self.devices[device].name
                ));
                self.move_place(device, place, 1 - from);
            }
            // Long enough that its conversations go on without it.
            "gone" if self.hosts.len() > 1 => {
                let host = b as usize % self.hosts.len();
                if a % 2 == 0 {
                    self.last_words(host).await;
                }
                self.tell(format!("server {host} is gone for long ({step})"));
                self.hosts[host].kill();
                self.join_servers(true);
                self.leap = 10_000;
                self.run((14 + c % 20) * 60_000).await;
                self.leap = 2_000;
                self.hosts[host].start().await;
                self.tell(format!("server {host} is back"));
            }
            // The same, after a time apart in which both sides changed who
            // is in their groups, so that these stand at the same step with
            // different keys.
            "split" if self.hosts.len() > 1 => {
                let host = b as usize % self.hosts.len();
                // Whoever is still on their way in would neither write nor
                // fail over, and a copy takes a moment to have them.
                self.let_everyone_in().await;
                self.run(30_000).await;
                self.tell(format!(
                    "server {host} goes on alone, then is gone ({step})"
                ));
                self.last_words(host).await;
                // Those at home elsewhere hear of nothing more there: a
                // device that knows of a change its own server lacks can't
                // take the conversation over.
                let others: Vec<usize> = (0..self.devices.len())
                    .filter(|&d| self.people[self.devices[d].person].home != host)
                    .collect();
                for &d in &others {
                    self.devices[d].drop_line(host);
                    self.devices[d].lines[host].retry_at = u64::MAX;
                }
                self.one_more_device(host, a);
                self.run(3_000).await;
                self.last_words(host).await;
                self.hosts[host].kill();
                for d in others {
                    self.devices[d].lines[host].retry_at = 0;
                }
                self.join_servers(true);
                self.leap = 10_000;
                self.run(16 * 60_000).await;
                self.one_more_device(1 - host, a);
                self.run((1 + c % 20) * 60_000).await;
                self.leap = 2_000;
                self.hosts[host].start().await;
                self.tell(format!("server {host} is back"));
            }
            "backup" => {
                let host = b as usize % self.hosts.len();
                self.tell(format!("server {host} is backed up ({step})"));
                self.back_up(host).await;
            }
            // The same backup may be put back more than once.
            "restore" => {
                let host = b as usize % self.hosts.len();
                if !self.backups.contains_key(&host) {
                    return None;
                }
                let declared = a % 3 > 0;
                self.tell(format!(
                    "server {host} is put back to its backup {} ({step})",
                    match declared {
                        true => "by moose restore",
                        false => "as a copy of its disk",
                    }
                ));
                let down = [0, 3_000, 40_000][c as usize % 3];
                let meanwhile = [5_000, 60_000, 600_000][c as usize / 3 % 3];
                // Whoever knows what the backup lacks comes only once the
                // server has gone on without that.
                let late = declared && host == 0 && a % 6 > 2;
                self.put_back(host, declared, down, meanwhile, late, None)
                    .await;
            }
            // Whoever lost a right since the backup uses it after the restore.
            "foul" => return self.use_a_lost_right(a as usize, b % 2 == 1, c).await,
            // Members with an app of their own making, one or two, keep the
            // community's encryption from working for as long as they can.
            "break" | "eject" => {
                let mut gang = self.let_breakers_in(1 + b as usize % 2).await;
                let channels = gang[0].channels().await.unwrap_or_default();
                let writers: Vec<usize> = self
                    .here()
                    .into_iter()
                    .filter(|&d| self.view(d, 0).is_some())
                    .collect();
                let (Some(channel), Some(victim)) = (pick(&channels, c / 6), pick(&writers, a))
                else {
                    self.breakers = gang;
                    return None;
                };
                let person = self.devices[victim].person;
                let victims: Vec<PublicKey> = self
                    .devices_of(person)
                    .iter()
                    .map(|&d| self.devices[d].key.public())
                    .collect();
                self.tell(format!(
                    "{} in {channel} by {} ({step})",
                    match step.act {
                        "break" => "the encryption is broken".to_owned(),
                        _ => format!("{} is taken out", self.people[person].name),
                    },
                    gang.iter()
                        .map(|b| b.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" and ")
                ));
                let until = super::clock::now_ms() + [10_000, 20_000, 40_000][c as usize % 3];
                let (mut ordered, mut round) = (0, a as usize);
                while super::clock::now_ms() < until {
                    for one in &mut gang {
                        one.open(self.hosts[0].door().unwrap(), &self.hosts[0].domain)
                            .await;
                        let did = match step.act {
                            "break" => one.breaks(channel, c / 3 % 2 == 1).await,
                            _ => one.takes_out(channel, &victims).await,
                        };
                        ordered += usize::from(did);
                    }
                    if round % 4 == 0 {
                        let device = writers[round / 4 % writers.len()];
                        self.write_if_allowed(device, 0, channel, "meanwhile");
                    }
                    round += 1;
                    self.run(500).await;
                }
                self.tell(format!("the server ordered {ordered} of their changes"));
                for one in &mut gang {
                    one.close();
                }
                self.breakers = gang;
            }
            _ => return None,
        }
        Some(())
    }

    /// `many` members with a changed app: those there are, and new ones for
    /// whoever was put out.
    async fn let_breakers_in(&mut self, many: usize) -> Vec<Breaker> {
        let mut gang = std::mem::take(&mut self.breakers);
        for i in 0..many.max(gang.len()) {
            if gang.len() == i {
                gang.push(Breaker::new(format!("mal{}", self.told.len() + i)));
            }
            // Longer after a restore, when newcomers wait.
            for tries in 0..100 {
                // Whoever was banned comes as somebody else.
                if tries % 90 == 4 {
                    gang[i] = Breaker::new(format!("mal{}", self.told.len() + i));
                }
                gang[i]
                    .open(self.hosts[0].door().unwrap(), &self.hosts[0].domain)
                    .await;
                if gang[i].channels().await.is_some() {
                    break;
                }
                gang[i].join(super::world::COMMUNITY_CODE).await;
                self.run(1_000).await;
            }
        }
        self.run(3_000).await;
        gang
    }

    /// `device` writes in `channel` of `place`, if its person may.
    fn write_if_allowed(&mut self, device: usize, place: usize, channel: u64, when: &str) {
        let need = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);
        let (me, now) = (self.me(device), super::clock::now_ms() / 1000);
        let may = |c: &Community| c.channel_permissions(&me, channel, now).contains(need);
        if !self.view(device, place).is_some_and(may) {
            return;
        }
        let body = self.next_text();
        self.tell(format!(
            "{} says {body:?} in {place} {channel}, {when}",
            self.devices[device].name
        ));
        let text = pb::Text {
            body,
            ..Default::default()
        };
        self.say(device, place, channel, Kind::Text(text), None);
    }

    /// Everyone at hand writes in every conversation `host` has.
    pub async fn everyone_writes(&mut self, host: usize, when: &str) {
        for device in self.here() {
            for place in 0..self.places.len() {
                let Some(seat) = self.devices[device].online_at(place) else {
                    continue;
                };
                if !seat.is_member() || seat.hub().0 != host {
                    continue;
                }
                let first = seat.engine.text_channels().first().map(|(id, _)| *id);
                if let Some(channel) = first {
                    self.write_if_allowed(device, place, channel, when);
                }
            }
        }
        self.run(500).await;
    }

    /// Someone at home on `host` gets one more device.
    fn one_more_device(&mut self, host: usize, by: u64) {
        let homes: Vec<usize> = self
            .here()
            .iter()
            .map(|&d| self.devices[d].person)
            .filter(|&p| self.people[p].home == host)
            .collect();
        if let Some(person) = pick(&homes, by) {
            let new = self.add_device(person);
            self.tell(format!(
                "{} gets {}",
                self.people[person].name, self.devices[new].name
            ));
        }
    }

    fn join_servers(&self, joined: bool) {
        for way in self.hosts.iter().flat_map(|h| &h.ways) {
            way.1.set(joined);
        }
    }

    /// Everyone writes in the conversations `host` has, which takes it and
    /// has no time to give it to the other server.
    async fn last_words(&mut self, host: usize) {
        self.join_servers(false);
        for device in self.here() {
            for place in 1..self.places.len() {
                let there = self.devices[device]
                    .online_at(place)
                    .is_some_and(|s| s.is_member() && s.hub().0 == host);
                let channel = self
                    .view(device, place)
                    .and_then(|c| c.channels.keys().next().copied());
                if let (true, Some(channel)) = (there, channel) {
                    let body = self.next_text();
                    self.tell(format!(
                        "{} says {body:?} in {place} {channel}, the last there",
                        self.devices[device].name
                    ));
                    self.say(
                        device,
                        place,
                        channel,
                        Kind::Text(pb::Text {
                            body,
                            ..Default::default()
                        }),
                        None,
                    );
                }
            }
        }
        self.run(500).await;
    }

    /// Every device in a call is told who is in its room, as LiveKit would.
    pub fn tell_rooms(&mut self) {
        let now = super::clock::now_ms();
        let mut rooms: std::collections::BTreeMap<(usize, u64), Vec<PublicKey>> =
            Default::default();
        for d in &self.devices {
            for s in &d.seats {
                for channel in &s.calls {
                    rooms
                        .entry((s.place.unwrap(), *channel))
                        .or_default()
                        .push(d.key.public());
                }
            }
        }
        for d in &mut self.devices {
            for s in &mut d.seats {
                for channel in s.calls.clone() {
                    s.engine
                        .call_room(channel, &rooms[&(s.place.unwrap(), channel)], now);
                }
            }
        }
    }
}

fn short(change: &Change) -> String {
    format!("{change:?}").chars().take(160).collect()
}

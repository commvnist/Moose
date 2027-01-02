//! Keeps what this server fetches by a name somebody gave away from its own
//! network: a push service is reached at public addresses only, and a name
//! that leads nowhere public is refused when it is given.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::limits::{Limiter, Places};

/// Whether `ip` is an address on the public internet: not loopback,
/// private, link-local, shared (CGNAT), multicast, documentation,
/// benchmarking or reserved, in either IP version, an IPv4 address inside
/// IPv6 judged as IPv4.
pub fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b))
                || a >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return public_address(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] & 0xffc0) == 0xfec0 // site-local
                || (s[0] == 0x0064 && s[1] == 0xff9b) // NAT64, an IPv4 address in disguise
                || s[0] == 0x2002 // 6to4, the same
                || (s[0] == 0x2001 && s[1] == 0) // Teredo, the same
                || s[..6] == [0, 0, 0, 0, 0, 0]) // IPv4-compatible
        }
    }
}

/// Resolves names to their public addresses only, so a fetch can't be
/// aimed at this server's own network, by its name or by a DNS answer
/// that changes between check and connection.
pub(crate) struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| public_address(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("it has no public address".into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(found.into_iter());
            Ok(addrs)
        })
    }
}

/// How many of the names people give are looked up at once: each holds one
/// of the threads that all of this server's work off the runtime shares, for
/// as long as the name server takes.
const LOOKED_UP: usize = 8;

/// That a name leads nowhere public is said at a whole one of these after it
/// was asked, so that the time doesn't tell a name in this server's own
/// network from one that nobody has.
const SAID_EACH: Duration = Duration::from_secs(1);

/// Whether a look-up failed because no name server answered, which says
/// nothing about the name. Rust passes on only the C library's words: the
/// first are glibc's, the others musl's.
fn unanswered(e: &std::io::Error) -> bool {
    let said = e.to_string();
    said.contains("Temporary failure") || said.contains("Try again")
}

/// The names people whom this server serves give as their push service's,
/// looked up as they give them.
pub(crate) struct Names {
    /// One look-up a minute for each person, ten at first.
    by_person: Limiter<String>,
    asking: Arc<Places<String>>,
    wait: Duration,
    /// Answers instead of a name server (`Config::push_look_up`).
    answers: Option<crate::config::LookUp>,
    /// By person, the name last found to lead nowhere public: what holds
    /// for it while they have none looked up.
    private: Mutex<HashMap<String, String>>,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            by_person: Limiter::new(1.0 / 60.0, 10.0),
            asking: Places::new(1, LOOKED_UP),
            wait: Duration::from_secs(5),
            answers: None,
            private: Mutex::default(),
        }
    }
}

impl Names {
    pub(crate) fn answered_by(answers: Option<crate::config::LookUp>) -> Self {
        Self {
            answers,
            ..Self::default()
        }
    }

    /// Whether the name `host`, which `person` gave, leads to no public
    /// address, and [`PublicOnly`] never connects to another; no while it
    /// can't be told, as where too many are being looked up. A name that
    /// leads nowhere counts like one in this server's own network, or the
    /// answer would tell which names there are.
    pub(crate) async fn only_private(&self, person: &str, host: &str) -> bool {
        let (name, answers) = (host.to_string(), self.answers);
        self.only_private_by(person, host, async move {
            if let Some(answers) = answers {
                return answers(&name);
            }
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            Ok(found.map(|a| a.ip()).collect())
        })
        .await
    }

    async fn only_private_by(
        &self,
        person: &str,
        host: &str,
        look: impl Future<Output = std::io::Result<Vec<IpAddr>>> + Send + 'static,
    ) -> bool {
        let (person, asked) = (person.to_string(), tokio::time::Instant::now());
        let before = || {
            let private = self.private.lock().expect("names lock");
            private.get(&person).is_some_and(|h| h == host)
        };
        let Some(place) = self.asking.take(person.clone()) else {
            return before();
        };
        if self.by_person.take(&person, Instant::now()).is_err() {
            return before();
        }
        // On its own, so that it keeps its place until it ends, however
        // short a time it is waited for.
        let looked = tokio::spawn(async move {
            let found = look.await;
            drop(place);
            found
        });
        let Ok(looked) = tokio::time::timeout(self.wait, looked).await else {
            return before();
        };
        let nowhere = match looked {
            Ok(Ok(found)) => !found.into_iter().any(public_address),
            Ok(Err(e)) => !unanswered(&e),
            Err(_) => false,
        };
        {
            let mut private = self.private.lock().expect("names lock");
            if nowhere {
                private.insert(person, host.to_string());
            } else {
                private.remove(&person);
            }
        }
        if nowhere {
            let steps = asked.elapsed().as_nanos() / SAID_EACH.as_nanos() + 1;
            let steps = u32::try_from(steps).unwrap_or(u32::MAX);
            tokio::time::sleep_until(asked + SAID_EACH * steps).await;
        }
        nowhere
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name server that never answers holds a thread for each name asked.
    #[tokio::test]
    async fn few_names_are_looked_up_at_once_until_each_look_up_ends() {
        let names = Names {
            wait: Duration::from_millis(20),
            ..Names::default()
        };
        let private = || async { Ok(vec!["10.0.0.1".parse().unwrap()]) };
        assert!(names.only_private_by("ada", "a.example", private()).await);
        let public = async { Ok(["10.0.0.1", "9.9.9.9"].map(|a| a.parse().unwrap()).to_vec()) };
        assert!(!names.only_private_by("ada", "a.example", public).await);

        // Never answers until told to: no longer waited for, it holds its place.
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let hangs = async move {
            let _ = ended.await;
            Ok(vec![])
        };
        assert!(!names.only_private_by("ada", "a.example", hangs).await);
        assert_eq!(names.asking.held(), 1);
        assert!(
            !names.only_private_by("ada", "b.example", private()).await,
            "a second at once"
        );
        assert!(names.only_private_by("bo", "a.example", private()).await);
        for n in 1..LOOKED_UP {
            assert!(
                !names
                    .only_private_by(&format!("p{n}"), "a.example", std::future::pending())
                    .await
            );
        }
        assert!(
            !names.only_private_by("bo", "b.example", private()).await,
            "more than all may"
        );
        end.send(()).unwrap();
        while names.asking.held() == LOOKED_UP {
            tokio::task::yield_now().await;
        }
        assert!(names.only_private_by("bo", "a.example", private()).await);
    }

    #[tokio::test]
    async fn one_person_has_few_names_looked_up() {
        let names = Names::default();
        let private = || async { Ok(vec!["10.0.0.1".parse().unwrap()]) };
        for _ in 0..10 {
            assert!(names.only_private_by("ada", "a.example", private()).await);
        }
        assert!(!names.only_private_by("ada", "b.example", private()).await);
        // What was found of a name holds meanwhile.
        assert!(names.only_private_by("ada", "a.example", private()).await);
        assert!(names.only_private_by("bo", "b.example", private()).await);
    }

    /// Whoever has an account can't tell which names the server's own network
    /// has: neither by the answer nor by how long it takes.
    #[tokio::test(start_paused = true)]
    async fn a_name_in_the_servers_network_is_answered_like_one_that_nobody_has() {
        let failed = |why: &str| Err(std::io::Error::other(why.to_string()));
        let private = || Ok(vec!["10.0.0.1".parse().unwrap()]);
        let none = || failed("failed to lookup address information: Name or service not known");
        for (found, takes) in [(private(), 1), (none(), 40), (none(), 900), (Ok(vec![]), 3)] {
            let (names, asked) = (Names::default(), tokio::time::Instant::now());
            let look = async move {
                tokio::time::sleep(Duration::from_millis(takes)).await;
                found
            };
            assert!(names.only_private_by("ada", "a.example", look).await);
            let took = asked.elapsed();
            assert!(
                took >= SAID_EACH && took < SAID_EACH + Duration::from_millis(5),
                "{took:?}"
            );
        }
        // Where no name server answers, nothing is known of the name.
        let again = "failed to lookup address information: Temporary failure in name resolution";
        let look = async move { failed(again) };
        assert!(
            !Names::default()
                .only_private_by("ada", "a.example", look)
                .await
        );
    }

    #[test]
    fn only_public_addresses_are_public() {
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "0.1.2.3",
            "192.0.0.8",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "192.0.2.1",
            "::1",
            "::",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "::7f00:1",
            "2002:7f00:1::1",
            "2002:c0a8:101::1",
            "2001:0:7f00:1::1",
            "fec0::1",
        ] {
            assert!(!public_address(private.parse().unwrap()), "{private}");
        }
        for public in [
            "1.1.1.1",
            "93.184.215.14",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(public_address(public.parse().unwrap()), "{public}");
        }
    }
}

//! Agent configuration links, swaps and watches files as only Unix lets it, so a Windows daemon keeps no library of
//! its own yet. It still asks another member to configure itself.

const UNAVAILABLE: &str = "Agent configuration is in active development and not yet available on Windows.";

pub(super) mod configuration {
    use super::super::Machines;
    use super::super::exchange::{Answer, ExchangeFailure, Request};
    use super::super::noise::PublicKey;
    use lithium_protocol::Home;
    use lithium_protocol::configuration::{Configuration as Status, Configure};
    use lithium_protocol::machines::MachinesAnswer;
    use std::io;
    use std::sync::Arc;

    pub(in crate::machines) mod peers {
        use super::super::super::noise::PublicKey;
        use serde::{Deserialize, Serialize};
        use std::collections::{BTreeMap, BTreeSet};

        pub(in crate::machines) type Selection = BTreeSet<String>;

        /// Never sent, since a Windows daemon never takes part. One a member sends anyway is read and refused.
        #[derive(Serialize, Deserialize)]
        pub(in crate::machines) struct Packet {
            #[serde(default)]
            pub(in crate::machines) routes: BTreeMap<PublicKey, Selection>,
            #[serde(default)]
            pub(in crate::machines) direct: Selection,
        }

        impl Packet {
            pub(in crate::machines) fn complete(&self, _: &Self) -> bool {
                true
            }
        }

        #[derive(Default)]
        pub(in crate::machines) struct Reports;

        impl Reports {
            pub(in crate::machines) fn offline(&self, _: PublicKey) {}

            pub(in crate::machines) fn disabled(&self, _: PublicKey) {}

            pub(in crate::machines) fn participating(&self, _: PublicKey) -> bool {
                false
            }
        }
    }

    pub(in crate::machines) struct Configuration {
        pub(in crate::machines) peer_status: peers::Reports,
    }

    impl Configuration {
        pub(in crate::machines) fn new(_: &Home) -> Self {
            Self { peer_status: peers::Reports }
        }

        pub(in crate::machines) fn participating(&self) -> bool {
            false
        }

        pub(in crate::machines) fn forget_peer(&self, _: PublicKey) -> io::Result<()> {
            Ok(())
        }
    }

    impl Machines {
        pub(in crate::machines) async fn remote_configuration(
            &self,
            name: &str,
            request: &Request,
        ) -> Result<MachinesAnswer, String> {
            let (key, addresses) = self.settings_target(name)?;
            match self.ask(&key, addresses, request).await {
                Ok(Answer::Configuration { result }) => result.map(|status| MachinesAnswer::Configuration { status }),
                Ok(Answer::PersonalSkills { result }) => {
                    result.map(|inventory| MachinesAnswer::PersonalSkills { inventory })
                }
                Ok(_) => Err("Update Lithium on that machine first".into()),
                Err(ExchangeFailure::NotTaken) => Err("Connection refused".into()),
                Err(_) => Ok(MachinesAnswer::Unreachable {
                    reason: "No reply. Refresh to check the configuration before trying again.".into(),
                }),
            }
        }

        pub(in crate::machines) async fn configure(self: &Arc<Self>, _: Configure) -> Result<Box<Status>, String> {
            Err(super::UNAVAILABLE.into())
        }

        pub(in crate::machines) async fn library_packet(
            self: &Arc<Self>,
            _: PublicKey,
            _: Option<peers::Packet>,
        ) -> Result<peers::Packet, String> {
            Err(super::UNAVAILABLE.into())
        }

        pub(in crate::machines) fn library_disconnected(&self, _: PublicKey) {}

        pub(in crate::machines) async fn watch_library(self: Arc<Self>) {
            std::future::pending().await
        }

        pub(crate) async fn watch_native_skills(self: Arc<Self>) {
            std::future::pending().await
        }

        pub(crate) fn is_library_merge(&self, _: &str) -> bool {
            false
        }
    }
}

pub(super) mod personal_skills {
    use lithium_protocol::configuration::PersonalSkills;

    pub(in crate::machines) async fn preview() -> Result<PersonalSkills, String> {
        Err(super::UNAVAILABLE.into())
    }
}

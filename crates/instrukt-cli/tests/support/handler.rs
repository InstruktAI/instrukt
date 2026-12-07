//! A published and activated responsibility, through the real CLI and native process boundary.
#![allow(
    dead_code,
    clippy::unwrap_used,
    reason = "shared isolated handler scenarios"
)]
use crate::{
    common::nats::NatsServer,
    fixtures::{documented, event_transport::Computer, runtime::FakeT3},
};
use instrukt_runner::transport::EventScope;

pub struct Handler {
    pub computer: Computer,
    pub runtime: FakeT3,
    pub nats: NatsServer,
    pub agents_before: Vec<u8>,
    session: String,
}
impl Handler {
    pub fn activate(role: Option<&str>, configure: impl FnOnce(&mut serde_yaml_ng::Value)) -> Self {
        let computer = Computer::new();
        let runtime = FakeT3::create(&computer.env);
        let nats = NatsServer::new();
        computer.config(&nats, None);
        let agents_before = write_agents(&computer, configure);
        let session = publish_and_start(
            &computer,
            &runtime,
            &nats,
            "respond",
            "example.changed",
            role,
        );
        Self {
            computer,
            runtime,
            nats,
            agents_before,
            session,
        }
    }

    /// Publish another responsibility on this computer and address its new assignment.
    pub fn activate_next(
        &mut self,
        procedure: &str,
        role: &str,
        configure: impl FnOnce(&mut serde_yaml_ng::Value),
    ) {
        self.agents_before = write_agents(&self.computer, configure);
        self.session = publish_and_start(
            &self.computer,
            &self.runtime,
            &self.nats,
            procedure,
            &format!("example.{procedure}"),
            Some(role),
        );
    }

    pub fn call(&self, args: &[&str]) -> assert_cmd::Command {
        let mut command = self.computer.env.instrukt(self.computer.project.path());
        command.env("T3CODE_THREAD_ID", &self.session).args(args);
        command
    }
    pub fn help(&self) -> String {
        let result = self.call(&["--help"]).assert().success();
        String::from_utf8_lossy(&result.get_output().stdout).into_owned()
    }
}

fn write_agents(computer: &Computer, configure: impl FnOnce(&mut serde_yaml_ng::Value)) -> Vec<u8> {
    let mut agents: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(instrukt_core::config::SHIPPED_AGENTS).unwrap();
    configure(&mut agents);
    let agents_before = serde_yaml_ng::to_string(&agents).unwrap().into_bytes();
    std::fs::write(
        computer.env.instrukt_home().join("agents.yaml"),
        &agents_before,
    )
    .unwrap();
    agents_before
}

fn publish_and_start(
    computer: &Computer,
    runtime: &FakeT3,
    nats: &NatsServer,
    procedure: &str,
    event_type: &str,
    role: Option<&str>,
) -> String {
    let previous = runtime.threads();
    let role = role
        .map(|role| format!("role: {role}\n"))
        .unwrap_or_default();
    computer.project.write(
        &format!("docs/domain/reactions/procedure/{procedure}.md"),
        &documented::snippet(
            "procedure",
            "Respond",
            "Answer a fact.",
            &format!("{role}subscription_home: project\nsubscriptions: [{event_type}]\n"),
            &[],
            "Inspect the current fact.\n",
        ),
    );
    computer
        .project
        .commit("docs: publish an independent responsibility");
    documented::sync(&computer.env, &computer.project);
    computer.tick();
    let event = serde_json::json!({"id":event_type,"type":event_type,"source":computer.computer(),"subject":"todo:sample","home":"project:fork","home_owner":"unresolved","time":"2026-11-05T00:00:00Z","data":{}});
    nats.publish(
        EventScope::Local.subject(),
        event_type,
        event.to_string().as_bytes(),
    );
    computer.tick();

    let mut created = runtime.threads();
    created.retain(|id| !previous.contains(id));
    assert_eq!(created.len(), 1, "the event starts one new assignment");
    created.pop().unwrap()
}

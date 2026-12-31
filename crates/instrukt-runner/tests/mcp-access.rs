//! OAuth clients declared ahead of any sign-in, in the real state database of
//! a computer that reaches no server.
use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, SecretSource, set_secret_in,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::machine_id;
use instrukt_outside::CallMeter;
use instrukt_runner::mcp::{
    Access, Caller, ServerRegistrationHint, list_company_clients, list_host_clients,
};
use jiff::Timestamp;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const HOST_SECRET: &str = "host-client-secret-9941";
const COMPANY_SECRET: &str = "company-client-secret-7733";

/// A computer with an ingress address, a client of its own and a company that
/// declares one.
struct Computer {
    _root: tempfile::TempDir,
    home: Home,
    company: ProjectSlug,
}

impl Computer {
    fn new() -> TestResult<Self> {
        let root = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(root.path().to_path_buf());
        let company = ProjectSlug::parse("beta")?;
        let folder = home.company_dir(&company);
        fsx::create_dir_all(&folder)?;
        let computer = machine_id(&home)?;
        fsx::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}
ingress: {{computer: '{computer}', port: 8787, url: 'https://ingress.example'}}
mcp_clients:
  shared: {{issuer: 'https://accounts.example', id: '${{CLIENT_ID}}', secret: '${{CLIENT_SECRET}}'}}
"
            ),
        )?;
        fsx::write(
            folder.join("company.yaml"),
            format!(
                "schema_version: {COMPANY_SCHEMA_VERSION}
company: beta
mcp:
  files:
    url: https://files.example/mcp
    description: Company files
    speaker_login: sign-in
    sign_in: {{client: {{id: '${{CLIENT_ID}}', secret: '${{CLIENT_SECRET}}'}}}}
"
            ),
        )?;
        for (source, id, secret) in [
            (SecretSource::Machine, "host-client", HOST_SECRET),
            (
                SecretSource::Company(company.clone()),
                "company-client",
                COMPANY_SECRET,
            ),
        ] {
            set_secret_in(&home, &source, "CLIENT_ID", id)?;
            set_secret_in(&home, &source, "CLIENT_SECRET", secret)?;
        }
        Ok(Self {
            _root: root,
            home,
            company,
        })
    }

    /// What `instrukt mcp list --company beta` tells of the client.
    fn hint(&self) -> TestResult<Option<ServerRegistrationHint>> {
        let access = Access {
            home: &self.home,
            caller: &Caller::default(),
            company: Some(&self.company),
            meter: &CallMeter::new(),
            speaker: &|_| Ok(None),
            sign_in_dm: &|_| Err("no message is sent".into()),
        };
        let listed = access.servers()?.into_iter().next();
        Ok(listed.and_then(|server| server.registration))
    }
}

#[test]
fn a_companys_declared_client_has_its_return_address_before_the_first_sign_in() -> TestResult {
    let computer = Computer::new()?;
    // The computer's own client is registered already.
    list_host_clients(&computer.home, Timestamp::now())?;
    let Some(ServerRegistrationHint::Uninitialized { message }) = computer.hint()? else {
        return Err("a client nobody asked for has an address".into());
    };
    insta::assert_snapshot!(message, @"declared client registration not initialized yet; run `instrukt mcp clients --company beta`");

    let asked = || list_company_clients(&computer.home, &computer.company, Timestamp::now());
    let clients = asked()?;
    let id = clients[0].return_id.clone().ok_or("no return id")?;
    let address = format!("https://ingress.example/hooks/inbound/sign-in/{id}");
    assert_eq!(clients[0].return_address.as_ref(), Some(&address));
    assert_eq!(
        computer.hint()?,
        Some(ServerRegistrationHint::Initialized {
            client_id: "company-client".into(),
            return_address: Some(address),
        })
    );
    assert_eq!(asked()?, clients, "the vendor knows the first address");
    Ok(())
}

#[test]
fn a_declared_clients_secret_is_neither_listed_nor_kept_in_the_state_database() -> TestResult {
    let computer = Computer::new()?;
    let now = Timestamp::now();
    let mut clients = list_host_clients(&computer.home, now)?;
    clients.extend(list_company_clients(
        &computer.home,
        &computer.company,
        now,
    )?);
    assert_eq!(
        clients.iter().map(|c| c.has_secret).collect::<Vec<_>>(),
        [true, true]
    );

    let mut told = serde_json::to_vec(&clients)?;
    for file in std::fs::read_dir(computer.home.state_dir())? {
        let path = file?.path();
        if path.is_file() {
            told.extend(std::fs::read(path)?);
        }
    }
    let holds = |text: &str| told.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(holds("host-client") && holds("company-client"));
    assert!(!holds(HOST_SECRET) && !holds(COMPANY_SECRET));
    Ok(())
}

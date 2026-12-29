//! The Widevine device (CDM) a fetch signs its license challenges with.
//!
//! Audible's Widevine path needs an L3 device file (`.wvd`). A fetch takes,
//! in this order:
//!
//! 1. the operator's own file (the `widevine_device` secret setting);
//! 2. the one kept in the account's sealed credentials (`widevine_b64`);
//! 3. a new one from an outside service ([`DeviceService`]): classic
//!    Libation's AudibleCdm, or the one the operator chose. It is asked only
//!    once the account's owner allows it, and never with the
//!    `device_service` setting off.
//!
//! A provisioned device goes back to the host inside the account's
//! credentials ([`AccountCdm::provisioned`]), which seals it, so an account
//! is provisioned once. This process also remembers it: fetches running
//! together share one request, and a fetch that fails after provisioning
//! does not ask again while the guest runs.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use audible_rs::auth::Authenticator;
use audible_rs::widevine::{provider, Cdm, Device};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use bookclerk_plugin_sdk::{AccountPermission, AccountPermissionGrant, PermissionKey, ServiceName};
use serde_json::Value;
use tokio::sync::OnceCell;
use url::Url;

use crate::error::{AudibleError, Result};
use crate::guest::authenticator_from_credentials;

/// Amazon Android device type id required for Widevine drmlicense grants.
const ANDROID_DEVICE_TYPE: &str = "A10KISP2GWF0E4";

/// Classic Libation's AudibleCdm endpoint, which answers a signed account
/// request with an L3 `.wvd` for that account.
const AUDIBLE_CDM_URL: &str =
    "https://ollj0gz40d.execute-api.us-west-2.amazonaws.com/default/AudibleCdm";

/// The name an account's owner is asked about for [`AUDIBLE_CDM_URL`].
const AUDIBLE_CDM_NAME: &str = "AudibleCdm";

/// Key of the manifest's `[[account_permissions]]` entry for the device file
/// service.
pub const DEVICE_SERVICE_PERMISSION: &str = "device_service";

/// The on/off setting that lets the plugin ask a service at all.
const DEVICE_SERVICE_SETTING: &str = "device_service";

/// The secret setting that holds the address of another service.
const SERVICE_ADDRESS_SETTING: &str = "device_service_url";

/// Largest device file accepted, in bytes. Real ones are a few KiB, and the
/// file must fit in the account's credentials (64 KiB) in base64 beside the
/// sign-in.
pub const MAX_WVD_BYTES: usize = provider::MAX_WVD_BYTES;

/// The credentials field that holds the account's device file in base64.
pub(crate) const WIDEVINE_FIELD: &str = "widevine_b64";

/// The secret setting that holds the operator's own device file in base64.
pub const OWN_DEVICE_SETTING: &str = "widevine_device";

/// The operator's own device file as the `widevine_device` setting holds it:
/// base64 text, not checked until a fetch needs it, so a bad value fails that
/// fetch and nothing else. It holds a private key, so its `Debug` shows only
/// the length.
#[derive(Clone, PartialEq, Eq)]
pub struct OwnDevice(String);

impl OwnDevice {
    /// Reads the setting from the instance's `SECRETS` object.
    ///
    /// # Arguments
    ///
    /// * `secrets` - The `SECRETS` binding as JSON; `Null` when the plugin
    ///   was given none.
    ///
    /// # Returns
    ///
    /// `None` when the setting is unset. Blank text is a device that does
    /// not load, so a mistake never falls back to the service.
    #[must_use]
    pub fn from_secrets(secrets: &Value) -> Option<Self> {
        let text = secrets.get(OWN_DEVICE_SETTING)?.as_str()?;
        Some(Self(text.to_owned()))
    }

    /// Checks that a fetch could use the setting: that its base64 decodes to
    /// a device file [`check_wvd`] accepts. Public so the `widevine_device`
    /// fuzz target and its replay test drive the decoding a fetch runs.
    ///
    /// # Errors
    ///
    /// Returns [`AudibleError::Widevine`] naming the setting, never quoting
    /// the value, when it does not.
    pub fn check(&self) -> Result<()> {
        self.load().map(|_| ())
    }

    /// Loads the device. White space in the base64 is ignored: tools wrap
    /// long lines.
    ///
    /// # Errors
    ///
    /// Returns [`AudibleError::Widevine`] naming the setting, never quoting
    /// the value, when it is not base64 or not a usable device file.
    fn load(&self) -> Result<WidevineCdm> {
        let encoded: String = self.0.split_ascii_whitespace().collect();
        STANDARD
            .decode(encoded)
            .map_err(|_| AudibleError::Widevine("the value is not base64".into()))
            .and_then(|bytes| load_wvd(&bytes))
            .map_err(|err| {
                AudibleError::Widevine(format!(
                    "the Audible plugin's `{OWN_DEVICE_SETTING}` setting: {err}"
                ))
            })
    }
}

impl std::fmt::Debug for OwnDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OwnDevice({} bytes)", self.0.len())
    }
}

/// Address of the device file service the operator chose, as the
/// `device_service_url` setting holds it. It may carry a key, so its `Debug`
/// shows only the length.
#[derive(Clone, PartialEq, Eq)]
pub struct ServiceAddress(String);

impl ServiceAddress {
    /// Reads the setting from the instance's `SECRETS` object.
    ///
    /// # Arguments
    ///
    /// * `secrets` - The `SECRETS` binding as JSON; `Null` when the plugin
    ///   was given none.
    ///
    /// # Returns
    ///
    /// `None` when the setting is unset. Text that is no address is kept, so
    /// a mistake fails the fetch instead of asking AudibleCdm.
    #[must_use]
    pub fn from_secrets(secrets: &Value) -> Option<Self> {
        let text = secrets.get(SERVICE_ADDRESS_SETTING)?.as_str()?;
        Some(Self(text.trim().to_owned()))
    }

    /// The address as a URL, and the host (with a port other than the
    /// scheme's) an account's owner is shown for it.
    ///
    /// # Returns
    ///
    /// `None` when it is not an `http` or `https` URL whose host can be
    /// named.
    fn parse(&self) -> Option<(Url, ServiceName)> {
        let url = Url::parse(&self.0).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let host = url.host_str()?;
        let name = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        Some((url, ServiceName::parse(&name)?))
    }
}

impl std::fmt::Debug for ServiceAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServiceAddress({} bytes)", self.0.len())
    }
}

/// The outside service one fetch may get a device file from.
#[derive(Clone, PartialEq, Eq)]
pub enum DeviceService {
    /// The operator turned the service off.
    Off,
    /// The operator's address for another service is not one.
    BadAddress,
    /// The account's owner has not allowed it: nothing is sent.
    NotAllowed(AccountPermission),
    /// The account's owner allows it.
    Allowed {
        /// Where to send the signed request.
        endpoint: Url,
        /// The name the owner allowed.
        name: ServiceName,
    },
}

impl DeviceService {
    /// Works out the service of one fetch.
    ///
    /// # Arguments
    ///
    /// * `source_config` - The instance's settings document; may be `null`.
    /// * `address` - The operator's own service, when the setting holds one.
    /// * `granted` - What the account's owner allows, as the host sent it
    ///   with the call.
    #[must_use]
    pub fn choose(
        source_config: &Value,
        address: Option<&ServiceAddress>,
        granted: &[AccountPermissionGrant],
    ) -> Self {
        if !crate::options::switch(source_config, DEVICE_SERVICE_SETTING, true) {
            return Self::Off;
        }
        let service = match address {
            Some(address) => address.parse(),
            None => Url::parse(AUDIBLE_CDM_URL)
                .ok()
                .zip(ServiceName::parse(AUDIBLE_CDM_NAME)),
        };
        let Some(((endpoint, name), permission)) =
            service.zip(PermissionKey::parse(DEVICE_SERVICE_PERMISSION))
        else {
            return Self::BadAddress;
        };
        let needed = AccountPermission {
            permission,
            service: name,
        };
        if needed.is_granted(granted) {
            Self::Allowed {
                endpoint,
                name: needed.service,
            }
        } else {
            Self::NotAllowed(needed)
        }
    }

    /// The endpoint to ask for a device file, and its name.
    ///
    /// # Errors
    ///
    /// Returns [`AudibleError::DeviceServiceNotAllowed`] until the account's
    /// owner allows it, and [`AudibleError::Widevine`] when the operator
    /// turned the service off or its address cannot be used (never quoting
    /// the address).
    fn endpoint(&self) -> Result<(&Url, &ServiceName)> {
        match self {
            Self::Off => Err(AudibleError::Widevine(format!(
                "this account has no Widevine device file, and the Audible plugin's \
                 `{DEVICE_SERVICE_SETTING}` setting is off; turn it on, or save your own file as \
                 its `{OWN_DEVICE_SETTING}` setting"
            ))),
            Self::BadAddress => Err(AudibleError::Widevine(format!(
                "the Audible plugin's `{SERVICE_ADDRESS_SETTING}` setting is not a web address"
            ))),
            Self::NotAllowed(needed) => Err(AudibleError::DeviceServiceNotAllowed(needed.clone())),
            Self::Allowed { endpoint, name } => Ok((endpoint, name)),
        }
    }
}

impl std::fmt::Debug for DeviceService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => f.write_str("Off"),
            Self::BadAddress => f.write_str("BadAddress"),
            Self::NotAllowed(needed) => write!(f, "NotAllowed({})", needed.service),
            Self::Allowed { name, .. } => write!(f, "Allowed({name})"),
        }
    }
}

/// Loaded Widevine CDM client.
pub struct WidevineCdm {
    /// Initialized Widevine L3 device used to mint license challenges.
    pub(crate) cdm: Cdm,
}

/// The bytes of a `.wvd` device file that [`check_wvd`] accepts. It holds a
/// private key, so its `Debug` shows only the length.
#[derive(Clone)]
pub(crate) struct Wvd(Arc<[u8]>);

impl Wvd {
    /// The file in base64, as the credentials carry it.
    pub(crate) fn to_base64(&self) -> String {
        STANDARD.encode(&self.0)
    }
}

impl std::fmt::Debug for Wvd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Wvd({} bytes)", self.0.len())
    }
}

/// Where the CDM of a fetch came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CdmOrigin {
    /// The operator's own file.
    Configured,
    /// The account's sealed credentials.
    Account,
    /// The provisioning service, in this process.
    Provisioned,
}

/// One account's CDM during a fetch: what its credentials hold, and what the
/// fetch provisioned.
pub(crate) struct AccountCdm<'a> {
    /// The account's credentials as the host sent them.
    credentials: &'a Value,
    /// The device this fetch got because the credentials had none.
    provisioned: Mutex<Option<Wvd>>,
}

impl<'a> AccountCdm<'a> {
    /// The CDM state of the account `credentials` belong to.
    pub(crate) fn new(credentials: &'a Value) -> Self {
        Self {
            credentials,
            provisioned: Mutex::new(None),
        }
    }

    /// The device file the credentials lack and the fetch got, for the host
    /// to seal with them; `None` when the fetch provisioned nothing.
    pub(crate) fn provisioned(&self) -> Option<Wvd> {
        self.provisioned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Loads the device kept in the credentials.
    ///
    /// # Returns
    ///
    /// `None` when they hold none, or one that does not load (logged).
    fn stored(&self) -> Option<WidevineCdm> {
        let encoded = self.credentials.get(WIDEVINE_FIELD)?.as_str()?;
        let loaded = STANDARD
            .decode(encoded)
            .map_err(|_| AudibleError::Widevine("the device file is not base64".into()))
            .and_then(|bytes| load_wvd(&bytes));
        match loaded {
            Ok(cdm) => Some(cdm),
            Err(err) => {
                tracing::warn!(error = %err, "the Widevine CDM kept with the account does not load");
                None
            }
        }
    }
}

/// Which provisioning a remembered device answers: the service asked and the
/// Audible device registration it was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProvisionKey {
    /// The provisioning service's URL.
    endpoint: String,
    /// Serial number of the account's Audible device registration, new at
    /// each sign-in.
    device_serial: String,
}

/// Devices provisioned by this process. Each cell is filled once, by the
/// first fetch that needs it; a failure leaves it empty for the next one.
static PROVISIONED: LazyLock<Mutex<HashMap<ProvisionKey, Arc<OnceCell<Wvd>>>>> =
    LazyLock::new(Mutex::default);

/// Finds the CDM for a Widevine fetch, provisioning one when the account has
/// none (see the [module docs](self) for the order).
///
/// An operator's own file that does not load is an error: whoever set one
/// chose not to ask the provisioning service.
///
/// # Arguments
///
/// * `own` - The operator's own device file, when the setting holds one.
/// * `account` - The account's credentials; remembers a provisioned device.
/// * `service` - The service that may be asked for a new one.
///
/// # Returns
///
/// The loaded CDM and where it came from.
///
/// # Errors
///
/// Returns [`AudibleError::Widevine`] when the operator's own file does not
/// load, or when the account has no usable device and provisioning is off or
/// fails, and [`AudibleError::DeviceServiceNotAllowed`] when the owner has not
/// allowed it.
pub(crate) async fn ensure_widevine_cdm(
    own: Option<&OwnDevice>,
    account: &AccountCdm<'_>,
    service: &DeviceService,
) -> Result<(WidevineCdm, CdmOrigin)> {
    if let Some(own) = own {
        return Ok((own.load()?, CdmOrigin::Configured));
    }
    if let Some(cdm) = account.stored() {
        return Ok((cdm, CdmOrigin::Account));
    }
    let (endpoint, name) = service.endpoint()?;
    let wvd = provisioned_wvd(account.credentials, endpoint, name).await?;
    let cdm = load_wvd(&wvd.0)?;
    *account
        .provisioned
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(wvd);
    Ok((cdm, CdmOrigin::Provisioned))
}

/// The device this process provisioned for the account's registration at
/// `endpoint`, asking the service when it has none yet. Fetches that arrive
/// together wait for the same request.
///
/// # Errors
///
/// Returns an error when the credentials do not decode or provisioning
/// fails.
async fn provisioned_wvd(credentials: &Value, endpoint: &Url, name: &ServiceName) -> Result<Wvd> {
    let auth = authenticator_from_credentials(credentials)?;
    let device_serial = auth.device_serial().ok_or_else(reconnect_needed)?;
    let key = ProvisionKey {
        endpoint: endpoint.to_string(),
        device_serial: device_serial.to_string(),
    };
    let cell = Arc::clone(
        PROVISIONED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key)
            .or_default(),
    );
    cell.get_or_try_init(|| provision(&auth, endpoint, name))
        .await
        .cloned()
}

/// Asks the provisioning service at `endpoint` for a new L3 device. Logs
/// and errors call it `name`: its address may hold a key.
///
/// The service proves the account by replaying a request this signs: one
/// `GET /1.0/account/information`. It gets that signed request with
/// its device token (`x-adp-token`), never the access or refresh token or
/// the signing key, so it cannot sign another.
///
/// # Errors
///
/// Returns [`AudibleError::Widevine`] when the account is not registered as
/// an Android device, has no signing key, or the service fails or answers
/// something that is not a device file.
async fn provision(auth: &Authenticator, endpoint: &Url, name: &ServiceName) -> Result<Wvd> {
    /// The request the service replays.
    const ACCOUNT_PATH: &str = "/1.0/account/information";

    let device_type = auth.device_type().unwrap_or("unknown");
    if device_type != ANDROID_DEVICE_TYPE {
        return Err(AudibleError::Widevine(format!(
            "Widevine L3 needs an Android-registered account (device_type={device_type:?}). \
             Re-connect Audible from the Bookclerk Accounts UI"
        )));
    }
    let signer = auth.signer().cloned().ok_or_else(reconnect_needed)?;
    let api_url = format!("https://api.audible.{}{ACCOUNT_PATH}", auth.locale().domain);
    let signed = tokio::task::spawn_blocking(move || signer.sign_request("GET", ACCOUNT_PATH, b""))
        .await
        .map_err(|err| AudibleError::Widevine(format!("CDM sign task failed: {err}")))?;

    tracing::info!(service = %name, "provisioning a Widevine L3 CDM");
    let bytes = provider::fetch_wvd(endpoint.as_str(), &api_url, &signed)
        .await
        .map_err(|err| {
            AudibleError::Widevine(err.to_string().replace(endpoint.as_str(), name.as_str()))
        })?;
    check_wvd(&bytes)?;
    tracing::info!(bytes = bytes.len(), "Widevine L3 CDM provisioned");
    Ok(Wvd(bytes.into()))
}

/// The error for a sign-in without the device data provisioning needs.
fn reconnect_needed() -> AudibleError {
    AudibleError::Widevine(
        "the account has no signing material; re-connect Audible from the Bookclerk Accounts UI"
            .into(),
    )
}

/// Checks that `bytes` are a `.wvd` device file a fetch could use: at most
/// [`MAX_WVD_BYTES`], a complete version 1 or 2 layout, and a readable RSA
/// private key.
///
/// # Arguments
///
/// * `bytes` - The file, from the provisioning service, the account's
///   credentials or the operator.
///
/// # Errors
///
/// Returns [`AudibleError::Widevine`] saying which rule failed, never
/// quoting the file.
pub fn check_wvd(bytes: &[u8]) -> Result<()> {
    load_wvd(bytes).map(|_| ())
}

/// Loads a device file under the rules of [`check_wvd`].
///
/// # Errors
///
/// As [`check_wvd`].
fn load_wvd(bytes: &[u8]) -> Result<WidevineCdm> {
    if bytes.len() > MAX_WVD_BYTES {
        return Err(AudibleError::Widevine(format!(
            "the device file is over {MAX_WVD_BYTES} bytes"
        )));
    }
    let device = Device::from_wvd(bytes)
        .map_err(|err| AudibleError::Widevine(format!("the device file does not parse: {err}")))?;
    let cdm = Cdm::from_device(&device)
        .map_err(|err| AudibleError::Widevine(format!("the device file does not load: {err}")))?;
    Ok(WidevineCdm { cdm })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// A synthetic L3 device file with a throwaway key (a fuzz seed).
    pub(crate) const DEVICE_FILE: &[u8] =
        include_bytes!("../../../../../fuzz/corpus/widevine_device/v2_android_l3");

    /// [`DEVICE_FILE`] as a provisioned device.
    pub(crate) fn device_file() -> Wvd {
        Wvd(DEVICE_FILE.into())
    }

    /// PEM of the throwaway key inside [`DEVICE_FILE`], for signing requests.
    fn signing_key_pem() -> String {
        let len = usize::from(DEVICE_FILE[7]) * 256 + usize::from(DEVICE_FILE[8]);
        let body = STANDARD.encode(&DEVICE_FILE[9..9 + len]);
        let label = "RSA PRIVATE KEY";
        let mut pem = format!("-----BEGIN {label}-----\n");
        for line in body.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).unwrap());
            pem.push('\n');
        }
        pem.push_str(&format!("-----END {label}-----\n"));
        pem
    }

    /// Credentials of an account registered as an Android device `serial`.
    pub(crate) fn credentials(serial: &str) -> Value {
        credentials_of(serial, ANDROID_DEVICE_TYPE)
    }

    /// Credentials of an account registered as a `device_type` `serial`.
    fn credentials_of(serial: &str, device_type: &str) -> Value {
        let auth = Authenticator::from_value(json!({
            "country_code": "us",
            "identity": {"customer_id": "amzn1.account.TEST"},
            "device": {"device_type": device_type, "serial": serial},
            "signing": {
                "adp_token": "{enc:synthetic-adp}",
                "device_private_key": signing_key_pem(),
            },
            "bearer": {
                "access_token": "Atna|synthetic",
                "refresh_token": "Atnr|synthetic",
                "expires": 9_999_999_999.0
            }
        }))
        .unwrap();
        crate::guest::credentials_json_from_auth(&auth, None).unwrap()
    }

    /// A provisioning service that answers `response` exactly `times` times.
    pub(crate) async fn provider_answering(response: ResponseTemplate, times: u64) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(response)
            .expect(times)
            .mount(&server)
            .await;
        server
    }

    /// The service at `url`, chosen by the operator and allowed by the
    /// account's owner.
    pub(crate) fn allowed(url: &str) -> DeviceService {
        let address = address(url);
        let DeviceService::NotAllowed(needed) =
            DeviceService::choose(&Value::Null, Some(&address), &[])
        else {
            panic!("nothing is allowed yet");
        };
        DeviceService::choose(&Value::Null, Some(&address), &[needed.into()])
    }

    /// The `device_service_url` setting holding `url`.
    fn address(url: &str) -> ServiceAddress {
        ServiceAddress::from_secrets(&json!({ SERVICE_ADDRESS_SETTING: url })).unwrap()
    }

    /// The error text of a refused [`ensure_widevine_cdm`].
    async fn refusal(own: Option<&OwnDevice>, creds: &Value, service: &DeviceService) -> String {
        let account = AccountCdm::new(creds);
        let err = ensure_widevine_cdm(own, &account, service)
            .await
            .err()
            .expect("no CDM");
        assert!(account.provisioned().is_none());
        assert!(matches!(err, AudibleError::Widevine(_)), "{err}");
        err.to_string()
    }

    #[tokio::test]
    async fn an_account_is_provisioned_once_and_sends_only_a_signed_request() {
        let server =
            provider_answering(ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE), 1).await;
        let creds = credentials("SERIAL-ONCE");
        let service = allowed(&server.uri());
        let (one, two) = (AccountCdm::new(&creds), AccountCdm::new(&creds));
        let (a, b) = tokio::join!(
            ensure_widevine_cdm(None, &one, &service),
            ensure_widevine_cdm(None, &two, &service),
        );
        assert_eq!(a.unwrap().1, CdmOrigin::Provisioned);
        assert_eq!(b.unwrap().1, CdmOrigin::Provisioned);
        // Both hand it back: whichever the host keeps, the account has it.
        for account in [&one, &two] {
            let wvd = account.provisioned().unwrap();
            assert_eq!(wvd.to_base64(), STANDARD.encode(DEVICE_FILE));
            assert_eq!(
                format!("{wvd:?}"),
                format!("Wvd({} bytes)", DEVICE_FILE.len())
            );
        }

        let sent: Vec<Request> = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&sent[0].body).unwrap();
        assert_eq!(
            body["Url"],
            "https://api.audible.com/1.0/account/information"
        );
        let headers = body["Headers"].as_object().unwrap();
        assert_eq!(headers.len(), 3);
        assert_eq!(headers["x-adp-token"], "{enc:synthetic-adp}");
        let text = String::from_utf8_lossy(&sent[0].body);
        assert!(!text.contains("Atna|") && !text.contains("Atnr|") && !text.contains("PRIVATE"));
    }

    #[tokio::test]
    async fn a_kept_device_is_used_without_asking_the_provider() {
        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let mut creds = credentials("SERIAL-KEPT");
        creds[WIDEVINE_FIELD] = json!(STANDARD.encode(DEVICE_FILE));
        // Also with provisioning off: `off` stops asking, not using.
        for service in [allowed(&server.uri()), DeviceService::Off] {
            let account = AccountCdm::new(&creds);
            let (_, origin) = ensure_widevine_cdm(None, &account, &service).await.unwrap();
            assert_eq!(origin, CdmOrigin::Account);
            assert!(account.provisioned().is_none());
        }
    }

    #[tokio::test]
    async fn a_kept_device_that_does_not_load_is_replaced() {
        for (serial, kept) in [("SERIAL-B64", "%%%"), ("SERIAL-GARBAGE", "Z2FyYmFnZQ==")] {
            let server =
                provider_answering(ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE), 1).await;
            let mut creds = credentials(serial);
            creds[WIDEVINE_FIELD] = json!(kept);
            let account = AccountCdm::new(&creds);
            let (_, origin) = ensure_widevine_cdm(None, &account, &allowed(&server.uri()))
                .await
                .unwrap();
            assert_eq!(origin, CdmOrigin::Provisioned);
            assert!(account.provisioned().is_some());
        }
    }

    #[tokio::test]
    async fn the_operators_own_file_wins_and_never_falls_back() {
        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let creds = credentials("SERIAL-OWN");
        let own = |text: &str| OwnDevice::from_secrets(&json!({ OWN_DEVICE_SETTING: text }));

        let blank = refusal(own(" \n").as_ref(), &creds, &allowed(&server.uri())).await;
        assert!(blank.contains(OWN_DEVICE_SETTING), "{blank}");
        for broken in ["own.wvd", &STANDARD.encode(b"WVD")] {
            let err = refusal(own(broken).as_ref(), &creds, &allowed(&server.uri())).await;
            assert!(err.contains(OWN_DEVICE_SETTING), "{err}");
            assert!(!err.contains(broken), "{err}");
        }

        // As a tool that wraps its lines writes it.
        let encoded = STANDARD.encode(DEVICE_FILE);
        let (first, rest) = encoded.split_at(76);
        for text in [encoded.clone(), format!("{first}\r\n{rest}\n")] {
            let own = own(&text);
            let account = AccountCdm::new(&creds);
            // Neither the service nor the owner is asked, whatever is allowed.
            for service in [allowed(&server.uri()), DeviceService::Off] {
                let (_, origin) = ensure_widevine_cdm(own.as_ref(), &account, &service)
                    .await
                    .unwrap();
                assert_eq!(origin, CdmOrigin::Configured);
            }
            assert!(account.provisioned().is_none());
            assert_eq!(
                format!("{:?}", own.unwrap()),
                format!("OwnDevice({} bytes)", text.len())
            );
        }
    }

    #[test]
    fn an_unset_setting_is_no_device() {
        for secrets in [Value::Null, json!({}), json!({ OWN_DEVICE_SETTING: 7 })] {
            assert_eq!(OwnDevice::from_secrets(&secrets), None);
        }
    }

    #[tokio::test]
    async fn provisioning_is_refused_when_off_or_the_sign_in_cannot_prove_itself() {
        let off = refusal(None, &credentials("SERIAL-OFF"), &DeviceService::Off).await;
        assert!(off.contains("`device_service` setting is off"), "{off}");
        let bad = refusal(None, &credentials("SERIAL-BAD"), &DeviceService::BadAddress).await;
        assert!(bad.contains(SERVICE_ADDRESS_SETTING), "{bad}");

        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let ios = credentials_of("SERIAL-IOS", "A2CZJZGLK2JJVM");
        let err = refusal(None, &ios, &allowed(&server.uri())).await;
        assert!(err.contains("Android-registered"), "{err}");

        let bare = Authenticator::from_value(json!({"country_code": "us"})).unwrap();
        let bare = crate::guest::credentials_json_from_auth(&bare, None).unwrap();
        let err = refusal(None, &bare, &allowed(&server.uri())).await;
        assert!(err.contains("re-connect Audible"), "{err}");
    }

    #[tokio::test]
    async fn a_failed_answer_is_refused_unquoted_and_asked_again_next_time() {
        let creds = credentials("SERIAL-FAIL");
        let server = MockServer::start().await;
        let echo = "{enc:synthetic-adp}";
        for response in [
            ResponseTemplate::new(502).set_body_string(echo),
            ResponseTemplate::new(200).set_body_string(echo),
            ResponseTemplate::new(200).set_body_bytes(vec![b'W'; MAX_WVD_BYTES + 1]),
        ] {
            Mock::given(method("POST"))
                .respond_with(response)
                .up_to_n_times(1)
                .expect(1)
                .mount(&server)
                .await;
            let err = refusal(None, &creds, &allowed(&server.uri())).await;
            assert!(!err.contains("synthetic-adp"), "{err}");
        }
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE))
            .expect(1)
            .mount(&server)
            .await;
        let account = AccountCdm::new(&creds);
        ensure_widevine_cdm(None, &account, &allowed(&server.uri()))
            .await
            .unwrap();
        assert!(account.provisioned().is_some());
    }

    #[test]
    fn a_device_file_over_the_cap_is_refused() {
        let mut long = DEVICE_FILE.to_vec();
        long.resize(MAX_WVD_BYTES, 0);
        assert!(check_wvd(&long).is_ok());
        long.push(0);
        assert!(check_wvd(&long).is_err());
    }

    /// Without the owner's permission nothing is sent, whatever else is
    /// set up, and the error says what to ask them.
    #[tokio::test]
    async fn an_account_whose_owner_allowed_nothing_sends_nothing() {
        let server = provider_answering(ResponseTemplate::new(500), 0).await;
        let creds = credentials("SERIAL-ASK");
        let other = AccountPermission::parse(DEVICE_SERVICE_PERMISSION, "AudibleCdm").unwrap();
        for granted in [vec![], vec![other.into()]] {
            let service =
                DeviceService::choose(&Value::Null, Some(&address(&server.uri())), &granted);
            let account = AccountCdm::new(&creds);
            let refused = ensure_widevine_cdm(None, &account, &service).await;
            let Err(AudibleError::DeviceServiceNotAllowed(needed)) = refused else {
                panic!("the owner is asked first");
            };
            assert_eq!(needed.permission.as_str(), DEVICE_SERVICE_PERMISSION);
            assert_eq!(format!("http://{}", needed.service), server.uri());
            assert!(account.provisioned().is_none());
        }
    }

    /// The signed request stays with the service the owner allowed.
    #[tokio::test]
    async fn a_redirect_to_another_server_is_not_followed() {
        let other = provider_answering(ResponseTemplate::new(200), 0).await;
        let moved = ResponseTemplate::new(307).insert_header("location", other.uri());
        let server = provider_answering(moved, 1).await;
        let creds = credentials("SERIAL-MOVED");
        refusal(None, &creds, &allowed(&server.uri())).await;
    }

    /// An address may hold a key: neither a failure nor `Debug` shows it.
    #[tokio::test]
    async fn the_address_of_the_service_is_never_quoted() {
        const SECRET: &str = "http://reader:hunter2@127.0.0.1:1/cdm?key=hunter2";
        let service = allowed(SECRET);
        assert_eq!(format!("{service:?}"), "Allowed(127.0.0.1:1)");
        assert!(!format!("{:?}", address(SECRET)).contains("hunter2"));
        let err = refusal(None, &credentials("SERIAL-SECRET"), &service).await;
        assert!(!err.contains("hunter2"), "{err}");
    }

    #[test]
    fn the_settings_choose_the_service_and_its_name() {
        let named = |address: Option<&str>| {
            let address = address.map(self::address);
            match DeviceService::choose(&Value::Null, address.as_ref(), &[]) {
                DeviceService::NotAllowed(needed) => Some(needed.service.as_str().to_owned()),
                DeviceService::BadAddress => None,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(named(None).as_deref(), Some("AudibleCdm"));
        for (url, name) in [
            ("https://CDM.example/x?k=1", Some("cdm.example")),
            (" https://cdm.example:443 ", Some("cdm.example")),
            ("http://127.0.0.1:9000/cdm", Some("127.0.0.1:9000")),
            ("https://[::1]/cdm", Some("[::1]")),
            // Never AudibleCdm in place of a mistake.
            ("", None),
            ("cdm.example", None),
            ("file:///etc/passwd", None),
        ] {
            assert_eq!(named(Some(url)).as_deref(), name, "{url}");
        }

        let off = json!({ DEVICE_SERVICE_SETTING: false });
        let grant = AccountPermission::parse(DEVICE_SERVICE_PERMISSION, "AudibleCdm").unwrap();
        let grants = [grant.into()];
        assert_eq!(
            DeviceService::choose(&off, None, &grants),
            DeviceService::Off
        );
        assert!(matches!(
            DeviceService::choose(&Value::Null, None, &grants),
            DeviceService::Allowed { endpoint, .. } if endpoint.as_str() == AUDIBLE_CDM_URL
        ));
        assert!(ServiceAddress::from_secrets(&Value::Null).is_none());
    }
}

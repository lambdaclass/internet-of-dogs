//! Provisioning resolution: the flash record first, then the build-time
//! variables, and never a value in an error.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use collar_app::provisioning::{
    BuildTimeEnv, Provisioning, ProvisioningError, ProvisioningSource, RuntimeCredentials,
    boot_config, resolve,
};
use embassy_futures::block_on;
use sim7080g::TlsConfig;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{ConfigStore, ProvisioningData};
use tracker_core::{DeviceConfig, TrackingMode};

type Flash = SimNorFlash<{ 4 * SECTOR_SIZE }>;
const REGION: std::ops::Range<u32> = 0..(4 * SECTOR_SIZE) as u32;

const FLASH_DEVICE: [u8; 16] = [0x11; 16];
const FLASH_TOKEN: &str = "ptk_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const BUILD_TOKEN: &str = "ptk_ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";

const ENV: BuildTimeEnv<'static> = BuildTimeEnv {
    device_id: Some("22222222-2222-2222-2222-222222222222"),
    device_token: Some(BUILD_TOKEN),
    backend_url: Some("https://build.internet-of-dogs.test"),
    ca_cert_name: Some("build.pem"),
    apn: Some("iot.build"),
};
const NO_ENV: BuildTimeEnv<'static> = BuildTimeEnv {
    device_id: None,
    device_token: None,
    backend_url: None,
    ca_cert_name: None,
    apn: None,
};

fn store() -> ConfigStore<Flash> {
    ConfigStore::new(Flash::new(), REGION).unwrap()
}

fn flash_record() -> ProvisioningData {
    ProvisioningData::new(
        FLASH_DEVICE,
        FLASH_TOKEN,
        "https://flash.internet-of-dogs.test",
        "iot.flash",
        "flash.pem",
    )
    .unwrap()
}

fn credentials(provisioning: &Provisioning) -> &RuntimeCredentials {
    let Some(credentials) = provisioning.credentials() else {
        panic!("not provisioned");
    };
    credentials
}

fn problem(env: &BuildTimeEnv<'_>) -> ProvisioningError {
    match block_on(resolve::<Flash>(None, env)) {
        Provisioning::Invalid(problem) => problem,
        Provisioning::Unprovisioned => panic!("unprovisioned"),
        Provisioning::Provisioned(credentials) => panic!("accepted: {credentials}"),
    }
}

#[test]
fn the_flash_record_wins_over_the_build_environment() {
    let mut store = store();
    block_on(store.save_provisioning(&flash_record())).unwrap();
    let provisioning = block_on(resolve(Some(&mut store), &ENV));
    let credentials = credentials(&provisioning);
    assert_eq!(credentials.source(), ProvisioningSource::Flash);
    assert_eq!(credentials.device_id(), FLASH_DEVICE);
    assert_eq!(credentials.apn(), "iot.flash");
    assert_eq!(credentials.ca_cert_name(), Some("flash.pem"));
    let endpoint = credentials.endpoint();
    assert_eq!(endpoint.base_url, "https://flash.internet-of-dogs.test");
    assert_eq!(endpoint.bearer_token, Some(FLASH_TOKEN));
}

#[test]
fn an_empty_or_unmounted_store_falls_back_to_the_build_environment() {
    let mut empty = store();
    for store in [Some(&mut empty), None] {
        let provisioning = block_on(resolve(store, &ENV));
        let credentials = credentials(&provisioning);
        assert_eq!(credentials.source(), ProvisioningSource::BuildTimeFallback);
        assert_eq!(credentials.device_id(), [0x22; 16]);
        assert_eq!(credentials.endpoint().bearer_token, Some(BUILD_TOKEN));
        let shown = credentials.to_string();
        assert!(shown.contains("[from build-time fallback]"), "{shown}");
        assert!(!shown.contains(&BUILD_TOKEN[4..20]), "token shown");
    }
}

#[test]
fn a_generic_build_is_unprovisioned() {
    let empty = BuildTimeEnv {
        device_id: Some(""),
        device_token: Some(""),
        backend_url: Some(""),
        // Neither of these makes a build provisioned by itself.
        ca_cert_name: Some("ca.pem"),
        apn: Some("iot"),
    };
    for env in [NO_ENV, empty] {
        assert!(matches!(
            block_on(resolve(Some(&mut store()), &env)),
            Provisioning::Unprovisioned
        ));
    }
}

#[test]
fn a_partial_or_malformed_environment_names_the_variable_not_the_value() {
    let missing = [
        (
            BuildTimeEnv {
                device_id: None,
                ..ENV
            },
            "INTERNET_OF_DOGS_DEVICE_ID",
        ),
        (
            BuildTimeEnv {
                device_token: Some(""),
                ..ENV
            },
            "INTERNET_OF_DOGS_DEVICE_TOKEN",
        ),
        (
            BuildTimeEnv {
                backend_url: None,
                ..ENV
            },
            "INTERNET_OF_DOGS_BACKEND_URL",
        ),
        (
            // Required because the backend is `https`.
            BuildTimeEnv {
                ca_cert_name: None,
                ..ENV
            },
            "INTERNET_OF_DOGS_CA_CERT_NAME",
        ),
    ];
    for (env, variable) in missing {
        assert_eq!(problem(&env), ProvisioningError::Missing(variable));
    }

    let malformed = [
        (
            BuildTimeEnv {
                device_id: Some("not-a-uuid"),
                ..ENV
            },
            "INTERNET_OF_DOGS_DEVICE_ID",
        ),
        (
            BuildTimeEnv {
                device_token: Some("ptk_secret-but-malformed"),
                ..ENV
            },
            "INTERNET_OF_DOGS_DEVICE_TOKEN",
        ),
        (
            BuildTimeEnv {
                backend_url: Some("ftp://build.internet-of-dogs.test"),
                ..ENV
            },
            "INTERNET_OF_DOGS_BACKEND_URL",
        ),
        (
            BuildTimeEnv {
                apn: Some("iot\"build"),
                ..ENV
            },
            "INTERNET_OF_DOGS_APN",
        ),
    ];
    for (env, variable) in malformed {
        let problem = problem(&env);
        assert!(
            matches!(problem, ProvisioningError::Variable(name, _) if name == variable),
            "{problem}"
        );
        assert!(!problem.to_string().contains("secret-but"), "{problem}");
    }
}

#[test]
fn a_plain_http_backend_needs_no_certificate() {
    let env = BuildTimeEnv {
        backend_url: Some("http://10.0.0.2:8080"),
        ca_cert_name: None,
        apn: None,
        ..ENV
    };
    let provisioning = block_on(resolve::<Flash>(None, &env));
    let credentials = credentials(&provisioning);
    assert_eq!(credentials.ca_cert_name(), None);
    assert_eq!(credentials.endpoint().tls, TlsConfig::PlainHttp);
    assert_eq!(credentials.apn(), "", "network-assigned");
}

#[test]
fn the_stored_configuration_is_used_only_for_the_provisioned_device() {
    let credentials = RuntimeCredentials::new(flash_record(), ProvisioningSource::Flash).unwrap();
    let defaults = DeviceConfig {
        device_id: FLASH_DEVICE,
        ..DeviceConfig::DEFAULT
    };
    assert_eq!(boot_config(None, &credentials), defaults);
    let own = DeviceConfig {
        config_version: 9,
        tracking_mode: TrackingMode::Live,
        ..defaults
    };
    assert_eq!(boot_config(Some(own), &credentials), own);
    let foreign = DeviceConfig {
        device_id: [0x33; 16],
        ..own
    };
    assert_eq!(boot_config(Some(foreign), &credentials), defaults);
}

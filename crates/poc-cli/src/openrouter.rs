use anyhow::{Result, ensure};
use poc_core::VendorBlueprint;
use poc_synth::SynthClient;
use poc_verify::RuntimeEnv;

const KEY_VAR: &str = "OPENROUTER_API_KEY";

fn valid_key(value: String) -> Result<String> {
    let key = value.trim();
    ensure!(
        key.strip_prefix("sk-or-v1-").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
        }),
        "expected an OpenRouter API key beginning with sk-or-v1-"
    );
    Ok(key.to_owned())
}

fn configured_key() -> Result<Option<String>> {
    if let Ok(value) = std::env::var(KEY_VAR)
        && !value.trim().is_empty()
    {
        return valid_key(value).map(Some);
    }
    stored_key()?.map(valid_key).transpose()
}

pub async fn client(replace: bool) -> Result<SynthClient> {
    if !replace && let Some(key) = configured_key()? {
        return SynthClient::for_openrouter(key);
    }
    prompt_and_store().await
}

pub fn readiness() -> Result<String> {
    ensure!(
        configured_key()?.is_some(),
        "run forge --openrouter in an interactive Windows terminal or set OPENROUTER_API_KEY"
    );
    Ok("OpenRouter key available".to_owned())
}

pub fn verification_env(blueprint: &VendorBlueprint) -> Result<RuntimeEnv> {
    if blueprint
        .required_env_vars
        .iter()
        .any(|name| name == KEY_VAR)
        && let Some(key) = configured_key()?
    {
        return RuntimeEnv::collect_with_secret(blueprint, Some((KEY_VAR, &key)));
    }
    RuntimeEnv::collect(blueprint)
}

#[cfg(windows)]
fn credential_entry() -> Result<keyring::Entry> {
    use anyhow::Context;
    keyring::Entry::new_with_target("poc-forge.openrouter", "poc-forge", "openrouter")
        .context("opening Windows Credential Manager entry")
}

#[cfg(windows)]
fn read_entry(entry: &keyring::Entry) -> Result<Option<String>> {
    use anyhow::Context;
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => {
            Err(error).context("reading the OpenRouter key from Windows Credential Manager")
        }
    }
}

#[cfg(windows)]
fn stored_key() -> Result<Option<String>> {
    read_entry(&credential_entry()?)
}

#[cfg(not(windows))]
fn stored_key() -> Result<Option<String>> {
    Ok(None)
}

#[cfg(windows)]
async fn prompt_and_store() -> Result<SynthClient> {
    use anyhow::Context;
    use std::io::IsTerminal;

    ensure!(
        std::io::stdin().is_terminal(),
        "an interactive terminal is required to enter your OpenRouter key; set OPENROUTER_API_KEY for noninteractive use"
    );
    let entry = credential_entry()?;
    let key = valid_key(
        rpassword::prompt_password("OpenRouter API key (saved to Windows Credential Manager): ")
            .context("reading the OpenRouter key from the terminal")?,
    )?;
    let client = SynthClient::for_openrouter(key.clone())?;
    client.check_openrouter_key().await?;
    entry
        .set_password(&key)
        .context("saving the OpenRouter key in Windows Credential Manager")?;
    eprintln!("OpenRouter key saved in Windows Credential Manager.");
    Ok(client)
}

#[cfg(not(windows))]
async fn prompt_and_store() -> Result<SynthClient> {
    anyhow::bail!(
        "Windows Credential Manager requires Windows; set OPENROUTER_API_KEY on this platform"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_openrouter_key_format_without_echoing_bad_input() -> Result<()> {
        let key = format!("sk-or-v1-{}", "a".repeat(64));
        assert_eq!(valid_key(format!(" {key}\n"))?, key);
        let input = "wrong-provider-private-value";
        let error = valid_key(input.into())
            .err()
            .ok_or_else(|| anyhow::anyhow!("expected validation error"))?;
        assert!(!error.to_string().contains(input));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a local Windows user credential vault"]
    fn windows_vault_round_trip_uses_a_disposable_entry() -> Result<()> {
        use anyhow::Context;
        let id = tempfile::tempdir()?;
        let account = id
            .path()
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .context("temporary account name")?;
        let entry = keyring::Entry::new("poc-forge.vault-test", account)?;
        assert!(read_entry(&entry)?.is_none());
        let test_value = "poc-forge disposable test value";
        entry.set_password(test_value)?;
        let read = keyring::Entry::new("poc-forge.vault-test", account)
            .map_err(anyhow::Error::from)
            .and_then(|fresh| read_entry(&fresh));
        entry.delete_credential()?;
        assert_eq!(read?.as_deref(), Some(test_value));
        assert!(read_entry(&entry)?.is_none());
        Ok(())
    }
}

//! `slack login` and `slack logout`: browser sign-in and keychain storage.
use crate::api::Slack;
use crate::auth::login::{self, LoginOptions};
use crate::auth::{self, Credentials, SecretStore};
use crate::cache::Cache;
use crate::cli::LoginArgs;
use crate::config::{Config, Workspace};
use crate::render::Theme;
use anyhow::{Result, bail};
use std::time::Duration;

/// Signs in through the browser (or a pasted cookie) and stores the session in the keychain.
pub async fn run(args: LoginArgs, json: bool) -> Result<()> {
    let theme = Theme::detect();
    let workspace = args.workspace.as_deref().map(normalize_domain).transpose()?;
    let cookie = args.cookie.as_deref().map(read_cookie).transpose()?;
    let options = LoginOptions {
        workspace,
        browser: args.browser,
        profile: args.profile,
        headless: args.headless,
        cookie,
        timeout: Duration::from_secs(args.timeout),
    };
    if options.cookie.is_none() {
        eprintln!("{} opening your browser, log in to Slack there. Waiting up to {}s…", theme.accent("→"), args.timeout);
    }
    let session = login::capture(&options).await?;
    let credentials = Credentials::new(&session.token, Some(&session.cookie));
    let slack = Slack::new(&Slack::api_url_from_env(), credentials.clone())?;
    let me = slack.auth_test().await?;
    let domain = session.domain;
    auth::keychain().set(&domain, &credentials.to_json())?;
    let workspace =
        Workspace { team_id: me.team_id.clone(), team_name: me.team.clone(), user_id: me.user_id.clone(), user_name: me.user.clone() };
    Config::load()?.with_workspace(&domain, workspace).save()?;
    Cache::for_workspace(&domain).clear().await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({"workspace": domain, "user": me.user, "team": me.team}))?);
        return Ok(());
    }
    println!(
        "{} logged in as {} @ {} {}",
        theme.ok("✓"),
        theme.bold(&me.user),
        theme.accent(&me.team),
        theme.dim("· stored in your keychain")
    );
    Ok(())
}

/// Forgets a workspace: keychain entry, config and cache.
pub async fn logout(workspace: Option<String>) -> Result<()> {
    let config = Config::load()?;
    let Some(domain) = workspace.or_else(|| config.default.clone()) else { bail!("nothing to log out from") };
    auth::keychain().delete(&domain)?;
    Cache::for_workspace(&domain).clear().await?;
    config.without_workspace(&domain).save()?;
    println!("{} forgot {domain}", Theme::detect().ok("✓"));
    Ok(())
}

/// The `d` cookie behind `--cookie`: the value itself, `-` for stdin, or a file holding it.
/// A copied cookie often carries line breaks, which no header value accepts.
fn read_cookie(spec: &str) -> Result<String> {
    let raw = if spec.starts_with("xoxd-") { spec.to_owned() } else { super::read_input(spec)? };
    Ok(raw.split_whitespace().collect())
}

fn normalize_domain(input: &str) -> Result<String> {
    let s = input.trim().trim_start_matches("https://").trim_start_matches("http://");
    let domain = s.split('/').next().unwrap_or("").trim_end_matches(".slack.com").to_lowercase();
    if domain.is_empty() || !domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("`{input}` does not look like a workspace domain (expected e.g. `acme` or `acme.slack.com`)");
    }
    Ok(domain)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn domains_normalize() {
        assert_eq!(normalize_domain("Acme").unwrap(), "acme");
        assert_eq!(normalize_domain("acme.slack.com").unwrap(), "acme");
        assert_eq!(normalize_domain("https://acme.slack.com/archives/C1").unwrap(), "acme");
        assert!(normalize_domain("").is_err());
        assert!(normalize_domain("bad domain").is_err());
    }

    #[test]
    fn a_cookie_value_is_taken_as_is() {
        assert_eq!(read_cookie("xoxd-abc%2Fdef").unwrap(), "xoxd-abc%2Fdef");
    }

    #[test]
    fn a_cookie_loses_every_whitespace() {
        assert_eq!(read_cookie("xoxd-ab\n cd\r\n\tef ").unwrap(), "xoxd-abcdef");
    }

    #[test]
    fn a_cookie_spec_that_is_not_a_value_is_read_as_a_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "xoxd-from\nfile\n").unwrap();
        assert_eq!(read_cookie(&file.path().display().to_string()).unwrap(), "xoxd-fromfile");
    }
}

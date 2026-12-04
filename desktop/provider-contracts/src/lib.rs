//! Pure schema-v1 provider-contract interpretation.
//!
//! This crate owns raw catalog parsing and semantic selection. It intentionally
//! has no configuration, environment, filesystem, process, or network boundary.

use std::{collections::BTreeSet, fmt};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const STATIC_PROVIDER_CONTRACTS_JSON: &str =
    include_str!("../../../catalog/provider-contracts.v1.json");

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderContractError(String);

impl ProviderContractError {
    fn catalog(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ProviderContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::error::Error for ProviderContractError {}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSource {
    #[default]
    ApiKey,
    #[serde(alias = "keychain_oauth")]
    CsswitchOauth,
    None,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPolicy {
    #[default]
    SavedCatalog,
    DynamicCatalog,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    ApiKey,
    #[serde(alias = "keychain_oauth")]
    CsswitchOauth,
    None,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthScheme {
    AnthropicXApiKey,
    AnthropicDual,
    Bearer,
    CsswitchOauth,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelDiscovery {
    BuiltinStatic,
    AnthropicModelsOrManual,
    OpenaiModelsOrManual,
    CodexAccountCatalog,
    None,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    AnthropicMessages,
    OpenaiChat,
    OpenaiResponses,
    CodexResponsesSse,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointPolicy {
    GatewayManagedOfficial,
    ProfileRequired,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointJoin {
    ManagedOfficial,
    AnthropicV1,
    OpenaiV1,
    OpenaiPath,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScratchPolicy {
    UpstreamProbe,
    GatewayOwnedAuth,
    Disabled,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeoutPolicy {
    pub connect_ms: u64,
    pub total_ms: u64,
    pub read_idle_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CachePolicy {
    pub normal_ttl_seconds: u64,
    pub stale_ttl_seconds: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderContract {
    pub id: String,
    pub template_ids: Vec<String>,
    pub api_formats: Vec<String>,
    pub adapter: String,
    pub auth_mode: AuthMode,
    pub auth_scheme: AuthScheme,
    pub credential_sources: Vec<CredentialSource>,
    pub default_credential_source: CredentialSource,
    pub model_policies: Vec<ModelPolicy>,
    pub default_model_policy: ModelPolicy,
    pub model_discovery: ModelDiscovery,
    pub transport: Transport,
    pub endpoint_policy: EndpointPolicy,
    pub endpoint_join: EndpointJoin,
    pub api_key_env: Option<String>,
    pub scratch_policy: ScratchPolicy,
    pub thinking_policy: String,
    #[serde(default)]
    pub upstream_client_version: Option<String>,
    pub timeouts: TimeoutPolicy,
    pub cache: CachePolicy,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderContractCatalog {
    pub schema_version: u32,
    pub contracts: Vec<ProviderContract>,
}

pub fn static_catalog_digest() -> String {
    format!(
        "{:x}",
        Sha256::digest(STATIC_PROVIDER_CONTRACTS_JSON.as_bytes())
    )
}

pub fn load_provider_contracts() -> Result<ProviderContractCatalog, ProviderContractError> {
    parse_provider_contracts(STATIC_PROVIDER_CONTRACTS_JSON)
}

/// Parses the embedded schema-v1 catalog before it is published as typed data.
///
/// Kept private so production callers can select only from the embedded catalog.
fn parse_provider_contracts(
    catalog_json: &str,
) -> Result<ProviderContractCatalog, ProviderContractError> {
    let catalog: ProviderContractCatalog = serde_json::from_str(catalog_json).map_err(|error| {
        ProviderContractError::catalog(format!("provider contract catalog JSON 解析失败：{error}"))
    })?;
    validate_provider_contracts(&catalog).map_err(ProviderContractError::catalog)?;
    Ok(catalog)
}

fn validate_provider_contracts(catalog: &ProviderContractCatalog) -> Result<(), String> {
    if catalog.schema_version != 1 {
        return Err(format!(
            "不支持的 provider contract schema_version：{}",
            catalog.schema_version
        ));
    }
    let mut ids = BTreeSet::new();
    let mut match_keys = BTreeSet::new();
    let allowed_adapters = [
        "deepseek",
        "qwen",
        "relay",
        "openai-custom",
        "openai-responses",
        "codex",
    ];
    let allowed_formats = ["anthropic", "openai_chat", "openai_responses"];
    if catalog.contracts.is_empty() {
        return Err("provider contract catalog 不能为空".into());
    }
    for contract in &catalog.contracts {
        if contract.id.trim().is_empty() || !ids.insert(contract.id.clone()) {
            return Err(format!("provider contract id 为空或重复：{}", contract.id));
        }
        if contract.template_ids.is_empty()
            || contract.api_formats.is_empty()
            || contract.adapter.trim().is_empty()
        {
            return Err(format!(
                "provider contract 匹配或 adapter 为空：{}",
                contract.id
            ));
        }
        if contract
            .template_ids
            .iter()
            .any(|value| value.trim().is_empty())
            || contract
                .api_formats
                .iter()
                .any(|value| value.trim().is_empty())
        {
            return Err(format!(
                "provider contract template_id/api_format 不得为空：{}",
                contract.id
            ));
        }
        if !allowed_adapters.contains(&contract.adapter.as_str())
            || contract
                .api_formats
                .iter()
                .any(|format| !allowed_formats.contains(&format.as_str()))
        {
            return Err(format!(
                "provider contract adapter/api_format 不在运行时允许列表：{}",
                contract.id
            ));
        }
        if !contract
            .credential_sources
            .contains(&contract.default_credential_source)
            || !contract
                .model_policies
                .contains(&contract.default_model_policy)
        {
            return Err(format!(
                "provider contract 默认策略不在允许集合：{}",
                contract.id
            ));
        }
        if contract
            .credential_sources
            .iter()
            .enumerate()
            .any(|(index, source)| contract.credential_sources[index + 1..].contains(source))
            || contract
                .model_policies
                .iter()
                .enumerate()
                .any(|(index, policy)| contract.model_policies[index + 1..].contains(policy))
        {
            return Err(format!(
                "provider contract credential/model policy 存在重复项：{}",
                contract.id
            ));
        }
        match contract.auth_mode {
            AuthMode::ApiKey if contract.api_key_env.as_deref().unwrap_or("").is_empty() => {
                return Err(format!(
                    "API-key contract 缺少 api_key_env：{}",
                    contract.id
                ));
            }
            AuthMode::CsswitchOauth | AuthMode::None if contract.api_key_env.is_some() => {
                return Err(format!(
                    "非 API-key contract 不得声明 api_key_env：{}",
                    contract.id
                ));
            }
            _ => {}
        }
        let expected_source = match contract.auth_mode {
            AuthMode::ApiKey => CredentialSource::ApiKey,
            AuthMode::CsswitchOauth => CredentialSource::CsswitchOauth,
            AuthMode::None => CredentialSource::None,
        };
        if contract.default_credential_source != expected_source
            || contract
                .credential_sources
                .iter()
                .any(|source| *source != expected_source)
        {
            return Err(format!(
                "provider contract auth_mode 与 credential_sources 不一致：{}",
                contract.id
            ));
        }
        if contract.timeouts.connect_ms == 0
            || contract.timeouts.total_ms < contract.timeouts.connect_ms
            || contract.timeouts.read_idle_ms == 0
        {
            return Err(format!("provider contract 超时策略非法：{}", contract.id));
        }
        if contract.cache.stale_ttl_seconds < contract.cache.normal_ttl_seconds {
            return Err(format!(
                "provider contract stale cache TTL 小于 normal TTL：{}",
                contract.id
            ));
        }
        if !matches!(
            contract.thinking_policy.as_str(),
            "" | "adaptive" | "enabled"
        ) {
            return Err(format!(
                "provider contract thinking_policy 非法：{}",
                contract.id
            ));
        }
        let has_codex_characteristic = contract.adapter == "codex"
            || contract.auth_mode == AuthMode::CsswitchOauth
            || contract
                .credential_sources
                .contains(&CredentialSource::CsswitchOauth)
            || contract.default_credential_source == CredentialSource::CsswitchOauth
            || contract.model_discovery == ModelDiscovery::CodexAccountCatalog
            || contract.transport == Transport::CodexResponsesSse
            || contract.scratch_policy == ScratchPolicy::GatewayOwnedAuth
            || contract
                .model_policies
                .contains(&ModelPolicy::DynamicCatalog)
            || contract.default_model_policy == ModelPolicy::DynamicCatalog;
        if has_codex_characteristic {
            let exact_codex_contract = contract.template_ids == ["codex"]
                && contract.api_formats == ["openai_responses"]
                && contract.adapter == "codex"
                && contract.auth_mode == AuthMode::CsswitchOauth
                && contract.auth_scheme == AuthScheme::CsswitchOauth
                && contract.credential_sources == [CredentialSource::CsswitchOauth]
                && contract.default_credential_source == CredentialSource::CsswitchOauth
                && contract.model_policies == [ModelPolicy::DynamicCatalog]
                && contract.default_model_policy == ModelPolicy::DynamicCatalog
                && contract.model_discovery == ModelDiscovery::CodexAccountCatalog
                && contract.transport == Transport::CodexResponsesSse
                && contract.endpoint_policy == EndpointPolicy::GatewayManagedOfficial
                && contract.endpoint_join == EndpointJoin::ManagedOfficial
                && contract.api_key_env.is_none()
                && contract.scratch_policy == ScratchPolicy::GatewayOwnedAuth
                && contract.thinking_policy.is_empty()
                && contract.upstream_client_version.as_deref() == Some("0.174.0")
                && contract.cache.normal_ttl_seconds == 300
                && contract.cache.stale_ttl_seconds == 86_400;
            if !exact_codex_contract {
                return Err(format!(
                    "Codex contract 必须使用完整且唯一的 OAuth/transport/cache 组合：{}",
                    contract.id
                ));
            }
        } else {
            let expected_transport = match contract.adapter.as_str() {
                "deepseek" | "relay" => Transport::AnthropicMessages,
                "qwen" | "openai-custom" => Transport::OpenaiChat,
                "openai-responses" => Transport::OpenaiResponses,
                _ => {
                    return Err(format!("非 Codex contract adapter 非法：{}", contract.id));
                }
            };
            let expected_endpoint = match contract.adapter.as_str() {
                "deepseek" | "qwen" => EndpointPolicy::GatewayManagedOfficial,
                _ => EndpointPolicy::ProfileRequired,
            };
            let expected_join = match contract.id.as_str() {
                "gemini-openai-chat" => EndpointJoin::OpenaiPath,
                _ => match contract.adapter.as_str() {
                    "deepseek" | "qwen" => EndpointJoin::ManagedOfficial,
                    "relay" => EndpointJoin::AnthropicV1,
                    "openai-custom" | "openai-responses" => EndpointJoin::OpenaiV1,
                    _ => {
                        return Err(format!("非 Codex contract adapter 非法：{}", contract.id));
                    }
                },
            };
            let expected_auth_scheme = match contract.id.as_str() {
                "opencode-go-anthropic" => AuthScheme::Bearer,
                _ => match contract.adapter.as_str() {
                    "deepseek" => AuthScheme::AnthropicXApiKey,
                    "relay" => AuthScheme::AnthropicDual,
                    "qwen" | "openai-custom" | "openai-responses" => AuthScheme::Bearer,
                    _ => {
                        return Err(format!("非 Codex contract adapter 非法：{}", contract.id));
                    }
                },
            };
            if contract.auth_mode != AuthMode::ApiKey
                || contract.auth_scheme != expected_auth_scheme
                || contract.scratch_policy != ScratchPolicy::UpstreamProbe
                || contract.transport != expected_transport
                || contract.endpoint_policy != expected_endpoint
                || contract.endpoint_join != expected_join
                || contract.cache.normal_ttl_seconds != 0
                || contract.cache.stale_ttl_seconds != 0
                || contract.upstream_client_version.is_some()
            {
                return Err(format!(
                    "API provider contract 的 auth/transport/endpoint/cache 组合非法：{}",
                    contract.id
                ));
            }

            let expected = match contract.id.as_str() {
                "deepseek-native" => (
                    &["deepseek"][..],
                    &["anthropic"][..],
                    "deepseek",
                    "DEEPSEEK_API_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::BuiltinStatic,
                    Transport::AnthropicMessages,
                    EndpointPolicy::GatewayManagedOfficial,
                    EndpointJoin::ManagedOfficial,
                    AuthScheme::AnthropicXApiKey,
                    "",
                ),
                "qwen-native" => (
                    &["qwen"][..],
                    &["openai_chat"][..],
                    "qwen",
                    "DASHSCOPE_API_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::BuiltinStatic,
                    Transport::OpenaiChat,
                    EndpointPolicy::GatewayManagedOfficial,
                    EndpointJoin::ManagedOfficial,
                    AuthScheme::Bearer,
                    "",
                ),
                "anthropic-relay" => (
                    &["glm", "xiaomi", "siliconflow", "minimax", "openrouter"][..],
                    &["anthropic"][..],
                    "relay",
                    "CSSWITCH_RELAY_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::AnthropicModelsOrManual,
                    Transport::AnthropicMessages,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::AnthropicV1,
                    AuthScheme::AnthropicDual,
                    "adaptive",
                ),
                "kimi-anthropic-relay" => (
                    &["kimi"][..],
                    &["anthropic"][..],
                    "relay",
                    "CSSWITCH_RELAY_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::OpenaiModelsOrManual,
                    Transport::AnthropicMessages,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::AnthropicV1,
                    AuthScheme::AnthropicDual,
                    "enabled",
                ),
                "custom-anthropic" => (
                    &["custom"][..],
                    &["anthropic"][..],
                    "relay",
                    "CSSWITCH_RELAY_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::AnthropicModelsOrManual,
                    Transport::AnthropicMessages,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::AnthropicV1,
                    AuthScheme::AnthropicDual,
                    "adaptive",
                ),
                "custom-openai-chat" => (
                    &["custom-openai", "custom"][..],
                    &["openai_chat"][..],
                    "openai-custom",
                    "CSSWITCH_OPENAI_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::OpenaiModelsOrManual,
                    Transport::OpenaiChat,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::OpenaiV1,
                    AuthScheme::Bearer,
                    "",
                ),
                "custom-openai-responses" => (
                    &["custom-openai-responses", "custom"][..],
                    &["openai_responses"][..],
                    "openai-responses",
                    "CSSWITCH_OPENAI_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::OpenaiModelsOrManual,
                    Transport::OpenaiResponses,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::OpenaiV1,
                    AuthScheme::Bearer,
                    "",
                ),
                "opencode-go-openai-chat" => (
                    &["opencode-go-openai"][..],
                    &["openai_chat"][..],
                    "openai-custom",
                    "CSSWITCH_OPENAI_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::OpenaiModelsOrManual,
                    Transport::OpenaiChat,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::OpenaiV1,
                    AuthScheme::Bearer,
                    "",
                ),
                "opencode-go-anthropic" => (
                    &["opencode-go-anthropic"][..],
                    &["anthropic"][..],
                    "relay",
                    "CSSWITCH_RELAY_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::AnthropicModelsOrManual,
                    Transport::AnthropicMessages,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::AnthropicV1,
                    AuthScheme::Bearer,
                    "",
                ),
                "grok-openai-chat" => (
                    &["grok"][..],
                    &["openai_chat"][..],
                    "openai-custom",
                    "CSSWITCH_OPENAI_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::OpenaiModelsOrManual,
                    Transport::OpenaiChat,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::OpenaiV1,
                    AuthScheme::Bearer,
                    "",
                ),
                "gemini-openai-chat" => (
                    &["gemini"][..],
                    &["openai_chat"][..],
                    "openai-custom",
                    "CSSWITCH_OPENAI_KEY",
                    &[ModelPolicy::SavedCatalog][..],
                    ModelPolicy::SavedCatalog,
                    ModelDiscovery::OpenaiModelsOrManual,
                    Transport::OpenaiChat,
                    EndpointPolicy::ProfileRequired,
                    EndpointJoin::OpenaiPath,
                    AuthScheme::Bearer,
                    "",
                ),
                _ => {
                    return Err(format!("未知 API provider contract id：{}", contract.id));
                }
            };
            let strings_equal = |actual: &[String], expected: &[&str]| {
                actual.len() == expected.len()
                    && actual
                        .iter()
                        .zip(expected.iter())
                        .all(|(actual, expected)| actual == expected)
            };
            if !strings_equal(&contract.template_ids, expected.0)
                || !strings_equal(&contract.api_formats, expected.1)
                || contract.adapter != expected.2
                || contract.api_key_env.as_deref() != Some(expected.3)
                || contract.model_policies != expected.4
                || contract.default_model_policy != expected.5
                || contract.model_discovery != expected.6
                || contract.transport != expected.7
                || contract.endpoint_policy != expected.8
                || contract.endpoint_join != expected.9
                || contract.auth_scheme != expected.10
                || contract.thinking_policy != expected.11
            {
                return Err(format!(
                    "API provider contract 偏离已验证运行时矩阵：{}",
                    contract.id
                ));
            }
        }
        for template_id in &contract.template_ids {
            for api_format in &contract.api_formats {
                if !match_keys.insert((template_id.clone(), api_format.clone())) {
                    return Err(format!(
                        "provider contract 匹配重复：template_id={template_id} api_format={api_format}"
                    ));
                }
            }
        }
    }
    let expected_ids: BTreeSet<String> = [
        "deepseek-native",
        "qwen-native",
        "anthropic-relay",
        "kimi-anthropic-relay",
        "custom-anthropic",
        "custom-openai-chat",
        "custom-openai-responses",
        "opencode-go-openai-chat",
        "opencode-go-anthropic",
        "grok-openai-chat",
        "gemini-openai-chat",
        "codex-oauth",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    if ids != expected_ids {
        return Err("provider contract catalog 缺少必需 contract 或含未知 contract".into());
    }
    Ok(())
}

pub fn contract_for(
    template_id: &str,
    api_format: &str,
) -> Result<ProviderContract, ProviderContractError> {
    let catalog = load_provider_contracts()?;
    let exact = catalog.contracts.into_iter().find(|contract| {
        contract.template_ids.iter().any(|id| id == template_id)
            && contract.api_formats.iter().any(|fmt| fmt == api_format)
    });
    exact.ok_or_else(|| {
        ProviderContractError::catalog(format!(
            "没有匹配的 provider contract：template_id={template_id} api_format={api_format}"
        ))
    })
}

/// Returns one validated contract selected by its stable catalog identity.
pub fn contract_by_id(id: &str) -> Result<ProviderContract, ProviderContractError> {
    load_provider_contracts()?
        .contracts
        .into_iter()
        .find(|contract| contract.id == id)
        .ok_or_else(|| {
            ProviderContractError::catalog(format!("没有匹配的 provider contract id：{id}"))
        })
}

/// Returns an adapter's sole contract, rejecting every absent or ambiguous selector.
pub fn contract_for_adapter(adapter: &str) -> Result<ProviderContract, ProviderContractError> {
    let matches: Vec<_> = load_provider_contracts()?
        .contracts
        .into_iter()
        .filter(|contract| contract.adapter == adapter)
        .collect();
    match matches.as_slice() {
        [contract] => Ok(contract.clone()),
        [] => Err(ProviderContractError::catalog(format!(
            "没有匹配的 provider contract adapter：{adapter}"
        ))),
        _ => Err(ProviderContractError::catalog(format!(
            "provider contract adapter 不唯一：{adapter}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed_catalog_value() -> serde_json::Value {
        serde_json::from_str(STATIC_PROVIDER_CONTRACTS_JSON).unwrap()
    }

    fn validate_value(value: serde_json::Value) -> Result<(), String> {
        parse_provider_contracts(&value.to_string())
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn static_provider_contracts_load_and_are_unambiguous() {
        let catalog = load_provider_contracts().unwrap();
        assert_eq!(catalog.schema_version, 1);
        assert_eq!(catalog.contracts.len(), 12);
        assert_eq!(static_catalog_digest().len(), 64);
        assert_eq!(
            contract_for("codex", "openai_responses")
                .unwrap()
                .default_credential_source,
            CredentialSource::CsswitchOauth
        );
    }

    #[test]
    fn custom_api_format_selects_distinct_runtime_contract() {
        assert_eq!(
            contract_for("custom", "openai_chat").unwrap().adapter,
            "openai-custom"
        );
        assert_eq!(
            contract_for("custom", "openai_responses").unwrap().adapter,
            "openai-responses"
        );
    }

    #[test]
    fn exact_contract_id_selection_returns_the_validated_contract() {
        let contract = contract_by_id("codex-oauth").unwrap();
        assert_eq!(contract.adapter, "codex");
        assert!(contract_by_id("missing-contract").is_err());
    }

    #[test]
    fn every_static_contract_has_the_same_digest_and_exact_selection() {
        let digest = static_catalog_digest();
        let catalog = load_provider_contracts().unwrap();
        for contract in catalog.contracts {
            for template_id in &contract.template_ids {
                for api_format in &contract.api_formats {
                    assert_eq!(
                        contract_for(template_id, api_format).unwrap().id,
                        contract.id
                    );
                    assert_eq!(static_catalog_digest(), digest);
                }
            }
        }
    }

    #[test]
    fn adapter_selection_requires_one_exact_contract() {
        assert_eq!(contract_for_adapter("codex").unwrap().id, "codex-oauth");
        assert!(contract_for_adapter("relay").is_err());
        assert!(contract_for_adapter("unknown").is_err());
    }

    #[test]
    fn catalog_rejects_unknown_fields_and_empty_contracts() {
        let mut unknown = parsed_catalog_value();
        unknown["contracts"][0]["surprise"] = serde_json::json!(true);
        assert!(validate_value(unknown).is_err());

        let mut empty = parsed_catalog_value();
        empty["contracts"] = serde_json::json!([]);
        assert!(validate_value(empty).is_err());
    }

    #[test]
    fn api_contract_runtime_matrix_rejects_behavior_mutations() {
        for (field, value) in [
            ("api_key_env", serde_json::json!("TYPO_API_KEY")),
            ("auth_scheme", serde_json::json!("bearer")),
            ("model_discovery", serde_json::json!("none")),
            ("api_formats", serde_json::json!(["openai_responses"])),
            ("thinking_policy", serde_json::json!("enabled")),
        ] {
            let mut mutated = parsed_catalog_value();
            mutated["contracts"][0][field] = value;
            assert!(
                validate_value(mutated).is_err(),
                "deepseek mutation {field} must fail closed"
            );
        }
    }

    #[test]
    fn codex_characteristics_are_bidirectionally_bound() {
        for (field, value) in [
            ("adapter", serde_json::json!("relay")),
            ("scratch_policy", serde_json::json!("upstream_probe")),
            ("model_policies", serde_json::json!(["required_fixed"])),
            (
                "cache",
                serde_json::json!({"normal_ttl_seconds": 400, "stale_ttl_seconds": 300}),
            ),
            ("upstream_client_version", serde_json::json!("0.0.0")),
        ] {
            let mut mutated = parsed_catalog_value();
            mutated["contracts"][11][field] = value;
            assert!(
                validate_value(mutated).is_err(),
                "Codex mutation {field} must fail closed"
            );
        }
    }

    #[test]
    fn duplicate_policy_entries_are_rejected() {
        let mut mutated = parsed_catalog_value();
        mutated["contracts"][0]["credential_sources"] = serde_json::json!(["api_key", "api_key"]);
        assert!(validate_value(mutated).is_err());

        let mut mutated = parsed_catalog_value();
        mutated["contracts"][0]["model_policies"] =
            serde_json::json!(["optional_fixed", "optional_fixed"]);
        assert!(validate_value(mutated).is_err());
    }

    #[test]
    fn legacy_keychain_oauth_value_reads_but_serializes_as_csswitch_oauth() {
        let source: CredentialSource = serde_json::from_str("\"keychain_oauth\"").unwrap();
        let mode: AuthMode = serde_json::from_str("\"keychain_oauth\"").unwrap();
        assert_eq!(source, CredentialSource::CsswitchOauth);
        assert_eq!(mode, AuthMode::CsswitchOauth);
        assert_eq!(
            serde_json::to_string(&source).unwrap(),
            "\"csswitch_oauth\""
        );
        assert_eq!(serde_json::to_string(&mode).unwrap(), "\"csswitch_oauth\"");
    }
}

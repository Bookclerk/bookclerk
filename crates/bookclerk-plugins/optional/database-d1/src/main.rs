//! Cloudflare D1 database plugin guest.

#![allow(clippy::missing_docs_in_private_items)]

use async_trait::async_trait;
use bookclerk_db_guest::set_connection;
use bookclerk_plugin_abi::db::{connect_params_from_bindings, DbConnectParams};
use bookclerk_plugin_abi::IsolationReq;
use bookclerk_plugin_abi::{AdapterExecuteRequest, AdapterTransaction, HostAdapterDatabaseSession};
use bookclerk_plugin_database_d1::adapter::D1Session;
use bookclerk_plugin_database_d1::provision::D1Provisioning;
use bookclerk_plugin_sdk::manifest_capabilities;
use bookclerk_plugin_sdk::{serve, ExecuteReply, PluginError};
use bookclerk_plugin_sdk::{
    AdapterDatabaseSession, BindingValues, Bindings, Database, Entrypoints, Invocation,
    InvocationPurpose, PluginDescribe, PluginWorker, ScalarLimits, FEATURE_SCALAR_LIMITS,
    PRODUCT_API_VERSION,
};

async fn connect_from_bindings(values: &BindingValues) -> Result<(), PluginError> {
    let params = connect_params_from_bindings(values)?;
    let DbConnectParams::D1 {
        account_id,
        database_id,
        api_base,
        api_token,
        ..
    } = params
    else {
        return Err(PluginError::invalid_params(
            "d1 guest received non-d1 database bindings",
        ));
    };
    let db = bookclerk_plugin_database_d1::open(api_base, account_id, database_id, api_token)
        .await
        .map_err(|e| PluginError::internal(e.to_string()))?;
    set_connection(db).await;
    Ok(())
}

/// Builds a dedicated per-binding proxy when the bindings target a named
/// plugin database binding, resolving (and provisioning) the D1 database by
/// name.
async fn binding_from_values(
    values: &BindingValues,
) -> Result<Option<(bookclerk_plugin_database_d1::D1Proxy, String)>, PluginError> {
    let Ok(DbConnectParams::D1 {
        account_id,
        api_base,
        api_token,
        binding: Some(binding),
        database_name,
        provision,
        ..
    }) = connect_params_from_bindings(values)
    else {
        return Ok(None);
    };
    let name = database_name.ok_or_else(|| {
        PluginError::invalid_params(format!(
            "database binding `{binding}` open is missing its databaseName"
        ))
    })?;
    let database_id = if provision {
        bookclerk_plugin_database_d1::ensure_database(&api_base, &account_id, &api_token, &name)
            .await
            .map_err(|e| PluginError::internal(format!("database binding `{binding}`: {e}")))?
    } else {
        bookclerk_plugin_database_d1::lookup_database(&api_base, &account_id, &api_token, &name)
            .await
            .map_err(|e| PluginError::internal(format!("database binding `{binding}`: {e}")))?
    };
    Ok(Some((
        bookclerk_plugin_database_d1::D1Proxy::new(api_base, account_id, database_id, api_token),
        name,
    )))
}

#[derive(Clone)]
struct D1Admin {
    api_base: String,
    account_id: String,
    api_token: String,
}

fn d1_admin_from_values(values: &BindingValues) -> Result<D1Admin, PluginError> {
    let params = connect_params_from_bindings(values)?;
    let DbConnectParams::D1 {
        api_base,
        account_id,
        api_token,
        ..
    } = params
    else {
        return Err(PluginError::invalid_params(
            "d1 guest received non-d1 database bindings",
        ));
    };
    Ok(D1Admin {
        api_base,
        account_id,
        api_token,
    })
}

/// Cloudflare D1 database guest.
struct D1Root;

#[async_trait(?Send)]
impl PluginWorker for D1Root {
    async fn describe(&self) -> Result<PluginDescribe, PluginError> {
        Ok(PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: "d1".into(),
            display_name: Some("Cloudflare D1".into()),
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
            scalar_limits: ScalarLimits::default().into(),
            capabilities: manifest_capabilities(include_str!("../plugin.toml"))?,
            sort_key: 5,
            ..PluginDescribe::default()
        })
    }

    async fn open(
        &self,
        invocation: Invocation,
        bindings: Bindings,
    ) -> Result<Entrypoints, PluginError> {
        match invocation.purpose {
            // `bookclerk config database setup d1`: no database is open yet; serve
            // only the guided setup, from the host's current settings.
            InvocationPurpose::Provision => {
                let config = bindings
                    .config
                    .json_value()
                    .unwrap_or(serde_json::Value::Null);
                return Ok(Entrypoints {
                    provisioning: Some(Box::new(D1Provisioning::new(
                        bookclerk_plugin_database_d1::provision::API_BASE,
                        config,
                    )?)),
                    ..Entrypoints::default()
                });
            }
            InvocationPurpose::Serve => {}
        }
        let values = bindings.values();
        let admin = d1_admin_from_values(&values)?;
        let database: Box<dyn Database> =
            if let Some((proxy, name)) = binding_from_values(&values).await? {
                Box::new(D1Database {
                    dedicated: Some((proxy, name)),
                    admin,
                })
            } else {
                connect_from_bindings(&values).await?;
                Box::new(D1Database {
                    dedicated: None,
                    admin,
                })
            };
        Ok(Entrypoints {
            database_adapter: Some(database),
            ..Entrypoints::default()
        })
    }
}

/// D1 database factory: shared library proxy, or a dedicated per-binding
/// proxy (its own Cloudflare D1 database) for named plugin bindings.
struct D1Database {
    dedicated: Option<(bookclerk_plugin_database_d1::D1Proxy, String)>,
    admin: D1Admin,
}

#[async_trait(?Send)]
impl Database for D1Database {
    async fn open_session(&self) -> Result<Box<dyn AdapterDatabaseSession>, PluginError> {
        Ok(Box::new(match &self.dedicated {
            Some((proxy, name)) => D1Session::for_binding(proxy.clone(), name.clone()),
            None => D1Session::new(None),
        }))
    }

    async fn drop_unit(&self, unit_ref: &str) -> Result<(), PluginError> {
        bookclerk_plugin_database_d1::delete_database(
            &self.admin.api_base,
            &self.admin.account_id,
            &self.admin.api_token,
            unit_ref,
        )
        .await
        .map_err(|e| PluginError::internal(e.to_string()))
    }

    fn host_session(&self) -> Option<Box<dyn HostAdapterDatabaseSession>> {
        if let Some((proxy, _)) = &self.dedicated {
            return Some(Box::new(D1DedicatedHostSession {
                proxy: proxy.clone(),
            }));
        }
        Some(Box::new(D1HostSession))
    }
}

struct D1DedicatedHostSession {
    proxy: bookclerk_plugin_database_d1::D1Proxy,
}

#[async_trait(?Send)]
impl HostAdapterDatabaseSession for D1DedicatedHostSession {
    async fn begin(
        &self,
        _isolation: IsolationReq,
    ) -> Result<Box<dyn AdapterTransaction>, PluginError> {
        Err(PluginError::unsupported(
            "D1 does not support interactive transactions",
        ))
    }

    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply, PluginError> {
        request.require_proofs()?;
        if !matches!(request.isolation, IsolationReq::AtomicBatch) {
            return Err(PluginError::unsupported(
                "D1 supports AtomicBatch isolation only",
            ));
        }
        self.proxy
            .run_typed_atomic(&request.request, request.guest_receipt, &request.proofs)
            .await
            .map_err(bookclerk_plugin_database_d1::atomic::plugin_error_from_d1)
    }
}

struct D1HostSession;

#[async_trait(?Send)]
impl HostAdapterDatabaseSession for D1HostSession {
    async fn begin(
        &self,
        _isolation: IsolationReq,
    ) -> Result<Box<dyn AdapterTransaction>, PluginError> {
        Err(PluginError::unsupported(
            "D1 does not support interactive transactions",
        ))
    }

    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply, PluginError> {
        request.require_proofs()?;
        if !matches!(request.isolation, IsolationReq::AtomicBatch) {
            return Err(PluginError::unsupported(
                "D1 supports AtomicBatch isolation only",
            ));
        }
        let proxy = bookclerk_plugin_database_d1::shared_proxy()
            .ok_or_else(|| PluginError::internal("d1 guest is not connected"))?;
        proxy
            .run_typed_atomic(&request.request, request.guest_receipt, &request.proofs)
            .await
            .map_err(bookclerk_plugin_database_d1::atomic::plugin_error_from_d1)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    serve(D1Root).await?;
    Ok(())
}

//! gRPC service helpers for exposing selected reth node APIs.

use alloy_eips::{
    eip1898::{BlockNumberOrTag, RpcBlockHash},
    eip2930::{AccessList, AccessListItem},
    BlockId,
};
use alloy_primitives::{
    hex,
    map::{AddressHashMap, B256HashMap},
    Address, Bytes, TxKind, B256, U256,
};
use alloy_rpc_types_eth::{
    state::{AccountOverride as RpcAccountOverride, StateOverride},
    BlockOverrides as RpcBlockOverrides, TransactionInput, TransactionRequest,
};
use reth_rpc_eth_api::{EthApiServer, EthApiTypes, FullEthApiServer, RpcTxReq};
use std::{collections::BTreeMap, future::Future, sync::Arc};
use tonic::{transport::Server, Request, Response, Status};
use tonic_reflection::server::Builder;

use reth_provider::BlockReader;

/// Generated protobuf types and service definitions.
#[allow(missing_docs)]
pub mod node {
    tonic::include_proto!("rethgrpc");
}

/// Encoded protobuf descriptor used by server reflection.
pub const FILE_DESCRIPTOR_SET: &[u8] = tonic::include_file_descriptor_set!("descriptor");

use node::node_service_server::{NodeService, NodeServiceServer};
use node::{BlockNumberResponse, Empty, EthCallRequest, EthCallResponse};

/// Handler used by the gRPC service to execute `eth_call` requests.
#[tonic::async_trait]
pub trait EthCallHandler: Send + Sync + 'static {
    /// Executes an `eth_call` request and returns the raw EVM output.
    async fn eth_call(&self, request: EthCallRequest) -> Result<EthCallResponse, Status>;
}

/// Default `eth_call` handler for servers that have not configured call execution.
#[derive(Debug, Default)]
pub struct UnsupportedEthCall;

#[tonic::async_trait]
impl EthCallHandler for UnsupportedEthCall {
    async fn eth_call(&self, _request: EthCallRequest) -> Result<EthCallResponse, Status> {
        Err(Status::unimplemented("eth_call is not configured for this gRPC server"))
    }
}

/// `eth_call` handler backed by the standard JSON-RPC `EthApiServer::call` implementation.
#[derive(Debug, Clone)]
pub struct RpcEthCallHandler<Eth> {
    eth_api: Eth,
}

impl<Eth> RpcEthCallHandler<Eth> {
    /// Creates an `eth_call` handler from the standard RPC `eth` API implementation.
    pub const fn new(eth_api: Eth) -> Self {
        Self { eth_api }
    }
}

#[tonic::async_trait]
impl<Eth> EthCallHandler for RpcEthCallHandler<Eth>
where
    Eth: FullEthApiServer,
    RpcTxReq<<Eth as EthApiTypes>::NetworkTypes>: From<TransactionRequest>,
{
    async fn eth_call(&self, request: EthCallRequest) -> Result<EthCallResponse, Status> {
        let transaction = request
            .transaction
            .ok_or_else(|| Status::invalid_argument("transaction is required"))
            .and_then(transaction_call_to_rpc)?
            .into();
        let block_id = request.block_id.map(block_id_to_rpc).transpose()?;
        let state_overrides = state_overrides_to_rpc(request.state_overrides)?;
        let block_overrides =
            request.block_overrides.map(block_overrides_to_rpc).transpose()?.map(Box::new);

        let output: Bytes = EthApiServer::call(
            &self.eth_api,
            transaction,
            block_id,
            state_overrides,
            block_overrides,
        )
        .await
        .map_err(rpc_error_to_status)?;

        Ok(eth_call_response(output))
    }
}

#[tonic::async_trait]
impl<F, Fut> EthCallHandler for F
where
    F: Fn(EthCallRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<EthCallResponse, Status>> + Send + 'static,
{
    async fn eth_call(&self, request: EthCallRequest) -> Result<EthCallResponse, Status> {
        self(request).await
    }
}

fn rpc_error_to_status(error: impl std::fmt::Display) -> Status {
    Status::internal(error.to_string())
}

fn eth_call_response(output: Bytes) -> EthCallResponse {
    EthCallResponse { output_hex: hex::encode_prefixed(&output), output: output.to_vec() }
}

fn transaction_call_to_rpc(call: node::TransactionCall) -> Result<TransactionRequest, Status> {
    Ok(TransactionRequest {
        from: call.from.map(|value| parse_address(&value, "transaction.from")).transpose()?,
        to: call
            .to
            .map(|value| parse_address(&value, "transaction.to").map(TxKind::Call))
            .transpose()?,
        gas_price: call
            .gas_price
            .as_deref()
            .map(|value| parse_u128(value, "transaction.gas_price"))
            .transpose()?,
        max_fee_per_gas: call
            .max_fee_per_gas
            .as_deref()
            .map(|value| parse_u128(value, "transaction.max_fee_per_gas"))
            .transpose()?,
        max_priority_fee_per_gas: call
            .max_priority_fee_per_gas
            .as_deref()
            .map(|value| parse_u128(value, "transaction.max_priority_fee_per_gas"))
            .transpose()?,
        max_fee_per_blob_gas: call
            .max_fee_per_blob_gas
            .as_deref()
            .map(|value| parse_u128(value, "transaction.max_fee_per_blob_gas"))
            .transpose()?,
        gas: call.gas,
        value: call
            .value
            .as_deref()
            .map(|value| parse_u256(value, "transaction.value"))
            .transpose()?,
        input: TransactionInput::maybe_input(call.input.map(Bytes::from)),
        nonce: call.nonce,
        chain_id: call.chain_id,
        access_list: (!call.access_list.is_empty())
            .then(|| {
                call.access_list
                    .into_iter()
                    .map(access_list_item_to_rpc)
                    .collect::<Result<Vec<_>, _>>()
                    .map(AccessList)
            })
            .transpose()?,
        transaction_type: call
            .transaction_type
            .map(|value| {
                u8::try_from(value).map_err(|_| {
                    Status::invalid_argument("transaction.transaction_type exceeds u8")
                })
            })
            .transpose()?,
        blob_versioned_hashes: (!call.blob_versioned_hashes.is_empty())
            .then(|| {
                call.blob_versioned_hashes
                    .into_iter()
                    .map(|value| parse_b256(&value, "transaction.blob_versioned_hashes"))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?,
        sidecar: None,
        authorization_list: None,
    })
}

fn access_list_item_to_rpc(item: node::AccessListItem) -> Result<AccessListItem, Status> {
    Ok(AccessListItem {
        address: parse_address(&item.address, "transaction.access_list.address")?,
        storage_keys: item
            .storage_keys
            .into_iter()
            .map(|value| parse_b256(&value, "transaction.access_list.storage_keys"))
            .collect::<Result<Vec<_>, _>>()?,
    })
}

fn block_id_to_rpc(block_id: node::BlockId) -> Result<BlockId, Status> {
    match block_id.kind.ok_or_else(|| Status::invalid_argument("block_id.kind is required"))? {
        node::block_id::Kind::Number(number) => {
            Ok(BlockId::Number(BlockNumberOrTag::Number(number)))
        }
        node::block_id::Kind::Tag(tag) => {
            let tag = node::BlockTag::try_from(tag)
                .map_err(|_| Status::invalid_argument("block_id.tag is invalid"))?;
            let tag = match tag {
                node::BlockTag::Unspecified | node::BlockTag::Latest => BlockNumberOrTag::Latest,
                node::BlockTag::Finalized => BlockNumberOrTag::Finalized,
                node::BlockTag::Safe => BlockNumberOrTag::Safe,
                node::BlockTag::Earliest => BlockNumberOrTag::Earliest,
                node::BlockTag::Pending => BlockNumberOrTag::Pending,
            };
            Ok(BlockId::Number(tag))
        }
        node::block_id::Kind::Hash(hash) => {
            let hash_value = parse_b256(&hash.hash, "block_id.hash")?;
            Ok(BlockId::Hash(RpcBlockHash::from_hash(hash_value, hash.require_canonical)))
        }
    }
}

fn state_overrides_to_rpc(
    overrides: Vec<node::AccountOverride>,
) -> Result<Option<StateOverride>, Status> {
    if overrides.is_empty() {
        return Ok(None);
    }

    let mut state_override = AddressHashMap::default();
    for override_account in overrides {
        let address = parse_address(&override_account.address, "state_overrides.address")?;
        state_override.insert(address, account_override_to_rpc(override_account)?);
    }

    Ok(Some(state_override))
}

fn account_override_to_rpc(
    override_account: node::AccountOverride,
) -> Result<RpcAccountOverride, Status> {
    Ok(RpcAccountOverride {
        balance: override_account
            .balance
            .as_deref()
            .map(|value| parse_u256(value, "state_overrides.balance"))
            .transpose()?,
        nonce: override_account.nonce,
        code: override_account.code.map(Bytes::from),
        state: storage_overrides_to_map(override_account.state, "state_overrides.state")?,
        state_diff: storage_overrides_to_map(
            override_account.state_diff,
            "state_overrides.state_diff",
        )?,
        move_precompile_to: override_account
            .move_precompile_to
            .map(|value| parse_address(&value, "state_overrides.move_precompile_to"))
            .transpose()?,
    })
}

fn storage_overrides_to_map(
    overrides: Vec<node::StorageOverride>,
    field: &'static str,
) -> Result<Option<B256HashMap<B256>>, Status> {
    if overrides.is_empty() {
        return Ok(None);
    }

    let mut map = B256HashMap::default();
    for item in overrides {
        map.insert(parse_b256(&item.key, field)?, parse_b256(&item.value, field)?);
    }
    Ok(Some(map))
}

fn block_overrides_to_rpc(overrides: node::BlockOverrides) -> Result<RpcBlockOverrides, Status> {
    Ok(RpcBlockOverrides {
        number: overrides
            .number
            .as_deref()
            .map(|value| parse_u256(value, "block_overrides.number"))
            .transpose()?,
        difficulty: overrides
            .difficulty
            .as_deref()
            .map(|value| parse_u256(value, "block_overrides.difficulty"))
            .transpose()?,
        time: overrides.time,
        gas_limit: overrides.gas_limit,
        coinbase: overrides
            .coinbase
            .map(|value| parse_address(&value, "block_overrides.coinbase"))
            .transpose()?,
        random: overrides
            .random
            .map(|value| parse_b256(&value, "block_overrides.random"))
            .transpose()?,
        base_fee: overrides
            .base_fee
            .as_deref()
            .map(|value| parse_u256(value, "block_overrides.base_fee"))
            .transpose()?,
        blob_base_fee: overrides
            .blob_base_fee
            .as_deref()
            .map(|value| parse_u256(value, "block_overrides.blob_base_fee"))
            .transpose()?,
        block_hash: (!overrides.block_hashes.is_empty())
            .then(|| {
                overrides
                    .block_hashes
                    .into_iter()
                    .map(|item| {
                        parse_b256(&item.hash, "block_overrides.block_hashes.hash")
                            .map(|hash| (item.number, hash))
                    })
                    .collect::<Result<BTreeMap<_, _>, _>>()
            })
            .transpose()?,
    })
}

fn parse_address(value: &[u8], field: &'static str) -> Result<Address, Status> {
    Address::try_from(value)
        .map_err(|_| Status::invalid_argument(format!("{field} must be exactly 20 bytes")))
}

fn parse_b256(value: &[u8], field: &'static str) -> Result<B256, Status> {
    B256::try_from(value)
        .map_err(|_| Status::invalid_argument(format!("{field} must be exactly 32 bytes")))
}

fn parse_u256(value: &str, field: &'static str) -> Result<U256, Status> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix("0x") {
        U256::from_str_radix(hex, 16)
    } else {
        value.parse()
    }
    .map_err(|err| Status::invalid_argument(format!("{field} is invalid U256: {err}")))
}

fn parse_u128(value: &str, field: &'static str) -> Result<u128, Status> {
    parse_u256(value, field)?
        .try_into()
        .map_err(|_| Status::invalid_argument(format!("{field} exceeds u128")))
}

/// gRPC node service implementation.
#[derive(Debug)]
pub struct GrpcServer<P, E = UnsupportedEthCall> {
    provider: Arc<P>,
    eth_call_handler: Arc<E>,
}

impl<P> GrpcServer<P> {
    /// Creates a gRPC server with only provider-backed endpoints enabled.
    pub fn new(provider: Arc<P>) -> Self {
        Self { provider, eth_call_handler: Arc::new(UnsupportedEthCall) }
    }
}

impl<P, E> GrpcServer<P, E> {
    /// Creates a gRPC server with a configured `eth_call` handler.
    pub fn with_eth_call_handler(provider: Arc<P>, eth_call_handler: Arc<E>) -> Self {
        Self { provider, eth_call_handler }
    }
}

#[tonic::async_trait]
impl<P, E> NodeService for GrpcServer<P, E>
where
    P: BlockReader + Send + Sync + 'static,
    E: EthCallHandler,
{
    async fn block_number(
        &self,
        _request: Request<Empty>,
    ) -> Result<Response<BlockNumberResponse>, Status> {
        let number =
            self.provider.best_block_number().map_err(|_| Status::internal("provider error"))?;

        Ok(Response::new(BlockNumberResponse { number }))
    }

    async fn eth_call(
        &self,
        request: Request<EthCallRequest>,
    ) -> Result<Response<EthCallResponse>, Status> {
        let response = self.eth_call_handler.eth_call(request.into_inner()).await?;
        Ok(Response::new(response))
    }
}

/// Starts the gRPC server only `eth_getBlock` with without an `eth_call` executor.
pub async fn start_grpc<P>(
    provider: Arc<P>,
    addr: std::net::SocketAddr,
) -> Result<(), Box<dyn std::error::Error>>
where
    P: BlockReader + Send + Sync + 'static,
{
    let service = GrpcServer::new(provider);
    let reflection_service = Builder::configure()
        .register_encoded_file_descriptor_set(FILE_DESCRIPTOR_SET)
        .build_v1()
        .unwrap();

    Server::builder()
        .add_service(reflection_service)
        .add_service(NodeServiceServer::new(service))
        .serve(addr)
        .await?;

    Ok(())
}

/// Starts the gRPC server with an `eth_call` executor.
pub async fn start_grpc_with_eth_call<P, E>(
    provider: Arc<P>,
    eth_call_handler: Arc<E>,
    addr: std::net::SocketAddr,
) -> Result<(), Box<dyn std::error::Error>>
where
    P: BlockReader + Send + Sync + 'static,
    E: EthCallHandler,
{
    let service = GrpcServer::with_eth_call_handler(provider, eth_call_handler);
    let reflection_service = Builder::configure()
        .register_encoded_file_descriptor_set(FILE_DESCRIPTOR_SET)
        .build_v1()
        .unwrap();

    Server::builder()
        .add_service(reflection_service)
        .add_service(NodeServiceServer::new(service))
        .serve(addr)
        .await?;

    Ok(())
}

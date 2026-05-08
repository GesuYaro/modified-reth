#![allow(missing_docs)]

#[global_allocator]
static ALLOC: reth_cli_util::allocator::Allocator = reth_cli_util::allocator::new_allocator();

#[cfg(all(feature = "jemalloc-prof", unix))]
#[unsafe(export_name = "_rjem_malloc_conf")]
static MALLOC_CONF: &[u8] = b"prof:true,prof_active:true,lg_prof_sample:19\0";

use clap::Parser;
use reth::cli::Cli;
use reth_ethereum_cli::chainspec::EthereumChainSpecParser;
use reth_grpc::{start_grpc_with_eth_call, RpcEthCallHandler};
use reth_node_ethereum::EthereumNode;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio;
use tracing::info;

fn main() {
    reth_cli_util::sigsegv_handler::install();

    // Enable backtraces unless a RUST_BACKTRACE value has already been explicitly provided.
    if std::env::var_os("RUST_BACKTRACE").is_none() {
        unsafe { std::env::set_var("RUST_BACKTRACE", "1") };
    }

    if let Err(err) = Cli::<EthereumChainSpecParser>::parse().run(async move |builder, _| {
        info!(target: "reth::cli", "Launching node");
        let handle = builder
            .node(EthereumNode::default())
            .extend_rpc_modules(move |context| {
                let provider = Arc::new(context.provider().clone());
                let eth_call_handler =
                    Arc::new(RpcEthCallHandler::new(context.registry.eth_api().clone()));
                let addr: SocketAddr = "127.0.0.1:50051".parse().unwrap();
                tokio::spawn(async move {
                    if let Err(err) =
                        start_grpc_with_eth_call(provider, eth_call_handler, addr).await
                    {
                        eprintln!("gRPC server error: {err}");
                    }
                });
                Ok(())
            })
            .launch_with_debug_capabilities()
            .await?;

        handle.wait_for_node_exit().await
    }) {
        eprintln!("Error: {err:?}");
        std::process::exit(1);
    }
}

use std::sync::Arc;

use alloy_primitives::{Address, StorageKey, BlockNumber, Bytes, StorageValue, B256, BlockHash};
use reth_errors::ProviderResult;
use reth_primitives_traits::{Account, Bytecode};
use reth_storage_api::{
    AccountReader, BlockHashReader, BytecodeReader, HashedPostStateProvider, StateProofProvider,
    StateProvider, StateRootProvider, StorageRootProvider,
};
use reth_trie::{updates::TrieUpdates, AccountProof, HashedPostState, HashedStorage, MultiProof, MultiProofTargets, StorageMultiProof, StorageProof, TrieInput};
use revm_database::BundleState;
#[cfg(hot_cache_logging)]
use tracing::debug;

use dashmap::DashMap;
// use alloy_primitives::{Address, StorageKey, StorageValue, BlockHash};

#[cfg(hot_cache_logging)]
macro_rules! hot_cache_log {
    ($($arg:tt)*) => {
        debug!($($arg)*);
    };
}

#[cfg(not(hot_cache_logging))]
macro_rules! hot_cache_log {
    ($($arg:tt)*) => {};
}

#[cfg(hot_cache_logging)]
fn hot_cache_count_slot(counter: &mut usize) {
    *counter += 1;
}

#[cfg(not(hot_cache_logging))]
fn hot_cache_count_slot(_: &mut usize) {}

pub struct HotDataSource {
    pub storage: DashMap<(Address, StorageKey), (StorageValue, BlockHash)>,
}

impl HotDataSource {

    pub fn new(storage: DashMap<(Address, StorageKey), (StorageValue, BlockHash)>) -> Self {
        Self { storage }
    }
    pub fn update_from_bundle(&self, bundle: &BundleState, block_hash: BlockHash) {
        let mut updated_slots = 0usize;

        for (address, account) in &bundle.state {
            for (slot, storage_slot) in &account.storage {
                if storage_slot.is_changed() {
                    hot_cache_count_slot(&mut updated_slots);
                    self.storage.insert(
                        (*address, StorageKey::from(*slot)),
                        (storage_slot.present_value, block_hash)
                    );

                    hot_cache_log!(
                        target: "chain_state::hot_provider",
                        %address,
                        slot = ?StorageKey::from(*slot),
                        value = ?storage_slot.present_value,
                        %block_hash,
                        "updated hot storage slot from bundle"
                    );
                }
            }
        }

        hot_cache_log!(
            target: "chain_state::hot_provider",
            %block_hash,
            updated_slots,
            "finished hot storage bundle update"
        );
    }
}



pub struct HotDataProvider<P> {
    inner: P,
    pub hot_data: Arc<HotDataSource>,
    state_root: B256,
}

impl<P> HotDataProvider<P> {
    pub const fn new(inner: P, hot_data: Arc<HotDataSource>, state_root: B256) -> Self {
        Self { inner, hot_data, state_root }
    }

    pub fn into_inner(self) -> P {
        self.inner
    }
}


impl<P> AccountReader for HotDataProvider<P>
where
    P: AccountReader,
{
    fn basic_account(&self, address: &Address) -> ProviderResult<Option<Account>> {
        self.inner.basic_account(address)
    }
}


impl<P> BlockHashReader for HotDataProvider<P>
where
    P: BlockHashReader,
{
    fn block_hash(&self, number: u64) -> ProviderResult<Option<B256>> {
        self.inner.block_hash(number)
    }

    fn canonical_hashes_range(&self, start: BlockNumber, end: BlockNumber) -> ProviderResult<Vec<B256>> {
        self.inner.canonical_hashes_range(start, end)
    }
}

impl<P> BytecodeReader for HotDataProvider<P>
where
    P: BytecodeReader,
{
    fn bytecode_by_hash(&self, code_hash: &B256) -> ProviderResult<Option<Bytecode>> {
        self.inner.bytecode_by_hash(code_hash)
    }
}

impl<P> StateRootProvider for HotDataProvider<P>
where
    P: StateRootProvider,
{
    fn state_root(&self, hashed_state: HashedPostState) -> ProviderResult<B256> {
        self.inner.state_root(hashed_state)
    }

    fn state_root_from_nodes(&self, input: TrieInput) -> ProviderResult<B256> {
        self.inner.state_root_from_nodes(input)
    }

    fn state_root_with_updates(&self, hashed_state: HashedPostState) -> ProviderResult<(B256, TrieUpdates)> {
        self.inner.state_root_with_updates(hashed_state)
    }

    fn state_root_from_nodes_with_updates(&self, input: TrieInput) -> ProviderResult<(B256, TrieUpdates)> {
       self.inner.state_root_from_nodes_with_updates(input)
    }
}

impl<P> StorageRootProvider for HotDataProvider<P>
where
    P: StorageRootProvider,
{
    fn storage_root(&self, address: Address, hashed_storage: HashedStorage) -> ProviderResult<B256> {
        self.inner.storage_root(address, hashed_storage)
    }


    fn storage_proof(&self, address: Address, slot: B256, hashed_storage: HashedStorage) -> ProviderResult<StorageProof> {
        self.inner.storage_proof(address, slot, hashed_storage)
    }

    fn storage_multiproof(&self, address: Address, slots: &[B256], hashed_storage: HashedStorage) -> ProviderResult<StorageMultiProof> {
        self.inner.storage_multiproof(address, slots, hashed_storage)
    }
}

impl<P> StateProofProvider for HotDataProvider<P>
where
    P: StateProofProvider,
{
    fn proof(&self, input: TrieInput, address: Address, slots: &[B256]) -> ProviderResult<AccountProof> {
        self.inner.proof(input, address, slots)
    }


    fn multiproof(&self, input: TrieInput, targets: MultiProofTargets) -> ProviderResult<MultiProof> {
        self.inner.multiproof(input, targets)
    }

    fn witness(&self, input: TrieInput, target: HashedPostState) -> ProviderResult<Vec<Bytes>> {
        self.inner.witness(input, target)
    }
}

impl<P> HashedPostStateProvider for HotDataProvider<P>
where
    P: HashedPostStateProvider,
{
    fn hashed_post_state(&self, bundle_state: &BundleState) -> HashedPostState {
        self.inner.hashed_post_state(bundle_state)
    }
}
impl<S: StateProvider> StateProvider for HotDataProvider<S> {
    fn storage(&self, address: Address, storage_key: StorageKey) -> ProviderResult<Option<StorageValue>> {
        if let Some(entry) = self.hot_data.storage.get(&(address, storage_key)) {
            let (value, cached_version) = *entry;
            if cached_version == self.state_root {
                hot_cache_log!(
                    target: "chain_state::hot_provider",
                    %address,
                    storage_key = ?storage_key,
                    value = ?value,
                    state_root = ?self.state_root,
                    "hot storage cache hit"
                );
                return Ok(Some(value));
            }

            hot_cache_log!(
                target: "chain_state::hot_provider",
                %address,
                storage_key = ?storage_key,
                cached_version = ?cached_version,
                state_root = ?self.state_root,
                "hot storage cache stale entry"
            );
        }

        let storage_value = self.inner.storage(address, storage_key)?;
        if let Some(value) = storage_value {
            self.hot_data.storage.insert((address, storage_key), (value, self.state_root));
            hot_cache_log!(
                target: "chain_state::hot_provider",
                %address,
                storage_key = ?storage_key,
                value = ?value,
                state_root = ?self.state_root,
                "hot storage cache miss; inserted fresh value"
            );
        } else {
            hot_cache_log!(
                target: "chain_state::hot_provider",
                %address,
                storage_key = ?storage_key,
                state_root = ?self.state_root,
                "hot storage cache miss; no value in backing provider"
            );
        }

        Ok(storage_value)
    }

    fn storage_by_hashed_key(&self, address: Address, hashed_storage_key: StorageKey) -> ProviderResult<Option<StorageValue>> {
        self.inner.storage_by_hashed_key(address, hashed_storage_key)
    }
}

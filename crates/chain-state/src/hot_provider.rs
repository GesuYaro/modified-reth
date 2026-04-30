use std::{collections::HashSet, sync::Arc};

use alloy_primitives::{Address, BlockHash, BlockNumber, Bytes, StorageKey, StorageValue, B256};
use reth_errors::ProviderResult;
use reth_primitives_traits::{Account, Bytecode};
use reth_storage_api::{
    AccountReader, BlockHashReader, BytecodeReader, HashedPostStateProvider, StateProofProvider,
    StateProvider, StateRootProvider, StorageRootProvider,
};
use reth_trie::{
    updates::TrieUpdates, AccountProof, HashedPostState, HashedStorage, MultiProof,
    MultiProofTargets, StorageMultiProof, StorageProof, TrieInput,
};
use revm_database::BundleState;

use dashmap::DashMap;


/// Shared storage cache for configured hot accounts.
#[derive(Debug)]
pub struct HotDataSource {
    pub storage: DashMap<(Address, StorageKey), (Option<StorageValue>, BlockHash)>,
    policy: HotCachePolicy,
}

/// Account selection policy for hot storage caching.
#[derive(Debug)]
pub enum HotCachePolicy {
    /// Cache no accounts.
    None,
    /// Cache every account.
    All,
    /// Cache only the configured accounts.
    Accounts(HashSet<Address>),
}

impl HotDataSource {
    /// Creates a hot data source without any configured hot accounts.
    pub fn new(storage: DashMap<(Address, StorageKey), (Option<StorageValue>, BlockHash)>) -> Self {
        Self::with_policy(storage, HotCachePolicy::None)
    }

    /// Creates a hot data source with the given cache policy.
    pub fn with_policy(
        storage: DashMap<(Address, StorageKey), (Option<StorageValue>, BlockHash)>,
        policy: HotCachePolicy,
    ) -> Self {
        Self { storage, policy }
    }

    /// Creates a hot data source with configured hot accounts addresses.
    pub fn with_hot_accounts(
        storage: DashMap<(Address, StorageKey), (Option<StorageValue>, BlockHash)>,
        hot_accounts: HashSet<Address>,
    ) -> Self {
        Self::with_policy(storage, HotCachePolicy::Accounts(hot_accounts))
    }

    /// Returns true if the given account should be cached.
    #[inline]
    pub fn should_cache_account(&self, address: &Address) -> bool {
        match &self.policy {
            HotCachePolicy::None => false,
            HotCachePolicy::All => true,
            HotCachePolicy::Accounts(accounts) => accounts.contains(address),
        }
    }

    /// Updates cached changed slots for configured hot accounts from a bundle state.
    pub fn update_from_bundle(&self, bundle: &BundleState, block_hash: BlockHash) {
        for (address, account) in &bundle.state {
            if !self.should_cache_account(address) {
                continue;
            }

            for (slot, storage_slot) in &account.storage {
                if storage_slot.is_changed() {
                    self.storage.insert(
                        (*address, StorageKey::from(*slot)),
                        (Some(storage_slot.present_value), block_hash)
                    );
                }
            }
        }
    }
}

/// Wrapper provider
pub struct HotDataProvider<P> {
    inner: P,
    pub hot_data: Arc<HotDataSource>,
    state_root: B256,
}

impl<P> HotDataProvider<P> {
    /// Creates a provider wrapper with a shared hot data cache.
    pub const fn new(inner: P, hot_data: Arc<HotDataSource>, state_root: B256) -> Self {
        Self { inner, hot_data, state_root }
    }

    /// Consumes the wrapper and returns the inner provider.
    pub fn into_inner(self) -> P {
        self.inner
    }
}


impl<P> AccountReader for HotDataProvider<P>
where
    P: AccountReader,
{
    /// Passes handling to inner provider
    fn basic_account(&self, address: &Address) -> ProviderResult<Option<Account>> {
        self.inner.basic_account(address)
    }
}

impl<P> BlockHashReader for HotDataProvider<P>
where
    P: BlockHashReader,
{
    /// Passes handling to inner provider
    fn block_hash(&self, number: u64) -> ProviderResult<Option<B256>> {
        self.inner.block_hash(number)
    }

    /// Passes handling to inner provider
    fn canonical_hashes_range(
        &self,
        start: BlockNumber,
        end: BlockNumber,
    ) -> ProviderResult<Vec<B256>> {
        self.inner.canonical_hashes_range(start, end)
    }
}

impl<P> BytecodeReader for HotDataProvider<P>
where
    P: BytecodeReader,
{
    /// Passes handling to inner provider
    fn bytecode_by_hash(&self, code_hash: &B256) -> ProviderResult<Option<Bytecode>> {
        self.inner.bytecode_by_hash(code_hash)
    }
}

impl<P> StateRootProvider for HotDataProvider<P>
where
    P: StateRootProvider,
{
    /// Passes handling to inner provider
    fn state_root(&self, hashed_state: HashedPostState) -> ProviderResult<B256> {
        self.inner.state_root(hashed_state)
    }

    /// Passes handling to inner provider
    fn state_root_from_nodes(&self, input: TrieInput) -> ProviderResult<B256> {
        self.inner.state_root_from_nodes(input)
    }

    /// Passes handling to inner provider
    fn state_root_with_updates(
        &self,
        hashed_state: HashedPostState,
    ) -> ProviderResult<(B256, TrieUpdates)> {
        self.inner.state_root_with_updates(hashed_state)
    }

    /// Passes handling to inner provider
    fn state_root_from_nodes_with_updates(
        &self,
        input: TrieInput,
    ) -> ProviderResult<(B256, TrieUpdates)> {
        self.inner.state_root_from_nodes_with_updates(input)
    }
}

impl<P> StorageRootProvider for HotDataProvider<P>
where
    P: StorageRootProvider,
{
    /// Passes handling to inner provider
    fn storage_root(
        &self,
        address: Address,
        hashed_storage: HashedStorage,
    ) -> ProviderResult<B256> {
        self.inner.storage_root(address, hashed_storage)
    }

    /// Passes handling to inner provider
    fn storage_proof(
        &self,
        address: Address,
        slot: B256,
        hashed_storage: HashedStorage,
    ) -> ProviderResult<StorageProof> {
        self.inner.storage_proof(address, slot, hashed_storage)
    }

    /// Passes handling to inner provider
    fn storage_multiproof(
        &self,
        address: Address,
        slots: &[B256],
        hashed_storage: HashedStorage,
    ) -> ProviderResult<StorageMultiProof> {
        self.inner.storage_multiproof(address, slots, hashed_storage)
    }
}

impl<P> StateProofProvider for HotDataProvider<P>
where
    P: StateProofProvider,
{
    /// Passes handling to inner provider
    fn proof(
        &self,
        input: TrieInput,
        address: Address,
        slots: &[B256],
    ) -> ProviderResult<AccountProof> {
        self.inner.proof(input, address, slots)
    }

    /// Passes handling to inner provider
    fn multiproof(
        &self,
        input: TrieInput,
        targets: MultiProofTargets,
    ) -> ProviderResult<MultiProof> {
        self.inner.multiproof(input, targets)
    }

    /// Passes handling to inner provider
    fn witness(&self, input: TrieInput, target: HashedPostState) -> ProviderResult<Vec<Bytes>> {
        self.inner.witness(input, target)
    }
}

impl<P> HashedPostStateProvider for HotDataProvider<P>
where
    P: HashedPostStateProvider,
{
    /// Passes handling to inner provider
    fn hashed_post_state(&self, bundle_state: &BundleState) -> HashedPostState {
        self.inner.hashed_post_state(bundle_state)
    }
}
impl<S: StateProvider> StateProvider for HotDataProvider<S> {
    /// Gets storage slot using hot cache if usable
    fn storage(
        &self,
        address: Address,
        storage_key: StorageKey,
    ) -> ProviderResult<Option<StorageValue>> {
        if !self.hot_data.should_cache_account(&address) {
            return self.inner.storage(address, storage_key);
        }

        if let Some(entry) = self.hot_data.storage.get(&(address, storage_key)) {
            let (value, cached_version) = *entry;
            if cached_version == self.state_root {
                return Ok(value);
            }
        }

        let storage_value = self.inner.storage(address, storage_key)?;
        self.hot_data.storage.insert((address, storage_key), (storage_value, self.state_root));

        Ok(storage_value)
    }

    /// Passes handling to inner provider
    fn storage_by_hashed_key(
        &self,
        address: Address,
        hashed_storage_key: StorageKey,
    ) -> ProviderResult<Option<StorageValue>> {
        self.inner.storage_by_hashed_key(address, hashed_storage_key)
    }
}

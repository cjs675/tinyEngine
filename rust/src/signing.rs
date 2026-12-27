//! Pure Rust EIP-712 signer for Tiny orders and all five cancel verbs.
//! Uses `tiny-keccak` + `k256` directly (zero OpenSSL, minimal compile time).

use crate::units::{OrderKind, Side};
use k256::ecdsa::SigningKey;
use thiserror::Error;
use tiny_keccak::{Hasher, Keccak};

pub const CHAIN_ID: u64 = 143;
pub const EXCHANGE_CONTRACT: &str = "0x77777777777777332de776de0d510de0706f6aa3";
pub const VENUE_NAME: &str = "tiny";
pub const ZERO_WORD: [u8; 32] = [0u8; 32];

const ORDER_DOMAIN_TYPEHASH_STR: &str =
    "EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)";
const CANCEL_DOMAIN_TYPEHASH_STR: &str =
    "EIP712Domain(string name,string version,uint256 chainId,bytes32 salt)";
const ORDER_TYPEHASH_STR: &str = "Order(address wallet,address account,bytes32 marketId,uint8 side,bool reduceOnly,uint256 price,uint256 amount,bytes32 metadata,bytes32 salt,uint256 deadline)";
const CANCEL_TYPEHASH_STR: &str = "Cancel(address wallet,address account,uint8 verb,bytes32 marketId,uint8 side,bytes32 orderId,bytes32 orderIds,uint32 windowMs,bytes32 salt,uint256 deadline)";

#[derive(Debug, Error)]
pub enum SignError {
    #[error("TINY_SIGNER_KEY must be 32 bytes of hex")]
    BadKey,
    #[error("expected {0}-byte hex string")]
    BadHex(usize),
    #[error("signing failed: {0}")]
    Crypto(String),
}

#[derive(Clone)]
pub struct OrderSigner {
    key: SigningKey,
    address: [u8; 20],
    address_hex: String,
    order_domain_sep: [u8; 32],
    cancel_domain_sep: [u8; 32],
}

impl OrderSigner {
    pub fn from_hex(private_key_hex: &str) -> Result<Self, SignError> {
        let bytes = decode_fixed_hex::<32>(private_key_hex).map_err(|_| SignError::BadKey)?;
        let key = SigningKey::from_bytes((&bytes).into()).map_err(|_| SignError::BadKey)?;
        let verifying = key.verifying_key().to_encoded_point(false);
        let pub_hash = keccak256(&verifying.as_bytes()[1..]);
        let mut address = [0u8; 20];
        address.copy_from_slice(&pub_hash[12..32]);
        let address_hex = format!("0x{}", hex::encode(address));

        let exchange = decode_fixed_hex::<20>(EXCHANGE_CONTRACT)?;
        let order_domain_sep = keccak256(&concat_words(&[
            keccak256(ORDER_DOMAIN_TYPEHASH_STR.as_bytes()),
            keccak256(b"TinyExchange"),
            keccak256(b"1"),
            word_u64(CHAIN_ID),
            word_address(&exchange),
        ]));
        let cancel_domain_sep = keccak256(&concat_words(&[
            keccak256(CANCEL_DOMAIN_TYPEHASH_STR.as_bytes()),
            keccak256(b"TinyAuthDomain"),
            keccak256(b"1"),
            word_u64(CHAIN_ID),
            keccak256(VENUE_NAME.as_bytes()),
        ]));

        Ok(Self {
            key,
            address,
            address_hex,
            order_domain_sep,
            cancel_domain_sep,
        })
    }

    pub fn address(&self) -> &[u8; 20] {
        &self.address
    }

    pub fn address_hex(&self) -> &str {
        &self.address_hex
    }

    pub fn sign_order(&self, wallet: &str, order: &OrderTerms) -> Result<String, SignError> {
        let wallet_bytes = decode_fixed_hex::<20>(wallet)?;
        let market_bytes = decode_fixed_hex::<32>(&order.market_id)?;
        let struct_hash = keccak256(&concat_words(&[
            keccak256(ORDER_TYPEHASH_STR.as_bytes()),
            word_address(&wallet_bytes),
            word_address(&self.address),
            market_bytes,
            word_u64(u64::from(order.side.order_code())),
            word_u64(u64::from(order.reduce_only)),
            word_u64(u64::from(order.price)),
            word_u64(order.amount),
            keccak256(order.kind.as_str().as_bytes()),
            word_u64(order.salt),
            word_u64(order.deadline),
        ]));
        self.sign_typed_digest(&self.order_domain_sep, &struct_hash)
    }

    pub fn sign_cancel(&self, wallet: &str, cancel: &CancelTerms) -> Result<String, SignError> {
        let wallet_bytes = decode_fixed_hex::<20>(wallet)?;
        let mut market_id = ZERO_WORD;
        let mut side = 0u64;
        let mut order_id = ZERO_WORD;
        let mut order_ids = ZERO_WORD;
        let mut window_ms = 0u64;
        let verb: u64;
        let salt: u64;
        let deadline: u64;

        match cancel {
            CancelTerms::CancelOrder {
                market_id: m,
                order_id: oid,
                salt: s,
                deadline: d,
            } => {
                verb = 1;
                market_id = decode_fixed_hex::<32>(m)?;
                order_id = word_u64(*oid);
                salt = *s;
                deadline = *d;
            }
            CancelTerms::CancelOrders {
                market_id: m,
                order_ids: oids,
                salt: s,
                deadline: d,
            } => {
                verb = 2;
                market_id = decode_fixed_hex::<32>(m)?;
                order_ids = order_ids_hash(oids);
                salt = *s;
                deadline = *d;
            }
            CancelTerms::CancelMarket {
                market_id: m,
                side: sd,
                salt: s,
                deadline: d,
            } => {
                verb = 3;
                market_id = decode_fixed_hex::<32>(m)?;
                side = u64::from(Side::cancel_code(*sd));
                salt = *s;
                deadline = *d;
            }
            CancelTerms::CancelAll {
                side: sd,
                salt: s,
                deadline: d,
            } => {
                verb = 4;
                side = u64::from(Side::cancel_code(*sd));
                salt = *s;
                deadline = *d;
            }
            CancelTerms::HeartbeatWindow {
                window_ms: w,
                salt: s,
                deadline: d,
            } => {
                verb = 5;
                window_ms = u64::from(*w);
                salt = *s;
                deadline = *d;
            }
        }

        let struct_hash = keccak256(&concat_words(&[
            keccak256(CANCEL_TYPEHASH_STR.as_bytes()),
            word_address(&wallet_bytes),
            word_address(&self.address),
            word_u64(verb),
            market_id,
            word_u64(side),
            order_id,
            order_ids,
            word_u64(window_ms),
            word_u64(salt),
            word_u64(deadline),
        ]));
        self.sign_typed_digest(&self.cancel_domain_sep, &struct_hash)
    }

    fn sign_typed_digest(&self, domain_sep: &[u8; 32], struct_hash: &[u8; 32]) -> Result<String, SignError> {
        let mut buf = [0u8; 66];
        buf[0] = 0x19;
        buf[1] = 0x01;
        buf[2..34].copy_from_slice(domain_sep);
        buf[34..66].copy_from_slice(struct_hash);
        let digest = keccak256(&buf);
        let (sig, rec_id) = self
            .key
            .sign_prehash_recoverable(&digest)
            .map_err(|e| SignError::Crypto(e.to_string()))?;
        let mut out = [0u8; 65];
        out[0..64].copy_from_slice(&sig.to_bytes());
        out[64] = rec_id.to_byte() + 27;
        Ok(format!("0x{}", hex::encode(out)))
    }
}

#[derive(Debug, Clone)]
pub struct OrderTerms {
    pub market_id: String,
    pub side: Side,
    pub reduce_only: bool,
    pub price: u32,
    pub amount: u64,
    pub kind: OrderKind,
    pub salt: u64,
    pub deadline: u64,
}

#[derive(Debug, Clone)]
pub enum CancelTerms {
    CancelOrder { market_id: String, order_id: u64, salt: u64, deadline: u64 },
    CancelOrders { market_id: String, order_ids: Vec<u64>, salt: u64, deadline: u64 },
    CancelMarket { market_id: String, side: Option<Side>, salt: u64, deadline: u64 },
    CancelAll { side: Option<Side>, salt: u64, deadline: u64 },
    HeartbeatWindow { window_ms: u32, salt: u64, deadline: u64 },
}

pub fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak::v256();
    let mut out = [0u8; 32];
    hasher.update(data);
    hasher.finalize(&mut out);
    out
}

pub fn order_ids_hash(order_ids: &[u64]) -> [u8; 32] {
    if order_ids.is_empty() {
        return ZERO_WORD;
    }
    let mut sorted = order_ids.to_vec();
    sorted.sort_unstable();
    let mut buf = Vec::with_capacity(sorted.len() * 32);
    for id in sorted {
        buf.extend_from_slice(&word_u64(id));
    }
    keccak256(&buf)
}

fn word_u64(v: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..32].copy_from_slice(&v.to_be_bytes());
    w
}

fn word_address(addr: &[u8; 20]) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..32].copy_from_slice(addr);
    w
}

fn concat_words(words: &[[u8; 32]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 32);
    for w in words {
        out.extend_from_slice(w);
    }
    out
}

fn decode_fixed_hex<const N: usize>(input: &str) -> Result<[u8; N], SignError> {
    let clean = input.strip_prefix("0x").or_else(|| input.strip_prefix("0X")).unwrap_or(input);
    let bytes = hex::decode(clean).map_err(|_| SignError::BadHex(N))?;
    bytes.try_into().map_err(|_| SignError::BadHex(N))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0x0101010101010101010101010101010101010101010101010101010101010101";
    const ADDR: &str = "0x1a642f0e3c3af545e7acbd38b07251b3990914f1";
    const WALLET: &str = "0x2222222222222222222222222222222222222222";
    const MARKET: &str = "0x1dc12646cf5dd73c1647baa714b5f21a393a14e43d41536c7089c66e8ed39065";
    const EXPECTED_ORDER_SIG: &str = "0x97fe83afcac2d3ae4bd62ab488baccdad35aa0da0147a236acdd6b68e93836e64af966d66571cdbd8e189e74b11aeadde9c5b536327d862c2752b44aa41d9e9a1b";
    const EXPECTED_CANCEL_SIG: &str = "0x4dc663d360241ef25209784b946fe02fd86a29d09c46e78f8cebadb82702b3c037a7d7aee3abcfe945c7710500d5bb341e677b5f0ab5d3b7c437f5358414d6f11b";

    #[test]
    fn reproduces_exact_doc_signatures() {
        let signer = OrderSigner::from_hex(KEY).unwrap();
        assert_eq!(signer.address_hex(), ADDR);

        let order_sig = signer
            .sign_order(
                WALLET,
                &OrderTerms {
                    market_id: MARKET.into(),
                    side: Side::Buy,
                    reduce_only: false,
                    price: 410_000,
                    amount: 5_000_000,
                    kind: OrderKind::Gtc,
                    salt: 1_797_970_611_185_000_000,
                    deadline: 0,
                },
            )
            .unwrap();
        assert_eq!(order_sig, EXPECTED_ORDER_SIG);

        let cancel_sig = signer
            .sign_cancel(
                WALLET,
                &CancelTerms::CancelOrder {
                    market_id: MARKET.into(),
                    order_id: 281_474_976_710_663,
                    salt: 1_797_970_611_185_000_001,
                    deadline: 1_797_970_731,
                },
            )
            .unwrap();
        assert_eq!(cancel_sig, EXPECTED_CANCEL_SIG);
    }
}

//! A member of a room or a user of a repeater, as the MeshCore apps behave. It
//! has its own encryption, so that a mistake in the firmware's doesn't cancel out.
use aes::{
    Aes128,
    cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit},
};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use terp_protocol::{
    AckPayload, AnonymousRequestPayload, DirectEncryptedPayload, Packet, Path, PathPlaintext,
    Payload, PayloadKind, RoutePath, RouteType,
};
use terp_repeater::app::identity::{Identity, PrivateKey};

const PLAIN: u8 = 0;
const CLI: u8 = 1;
const SIGNED: u8 = 2;

/// A post as it was sent to a member.
#[derive(Clone, Debug, PartialEq)]
pub struct Post {
    pub timestamp: u32,
    pub author: [u8; 4],
    pub text: String,
}

pub struct Member {
    id: Identity,
    room: [u8; 32],
    secret: [u8; 32],
    /// The route to the room, once it's known.
    pub route: Option<Path>,
    /// Its own clock, which moves with every message.
    pub clock: u32,
    /// Whether it confirms posts and says which route a flood took.
    pub confirms: bool,
    /// Every post sent to it, repeated ones too.
    pub got: Vec<Post>,
    pub acks: Vec<Vec<u8>>,
    pub responses: Vec<Vec<u8>>,
    pub cli: Vec<String>,
}

fn mac(secret: &[u8; 32], ciphertext: &[u8]) -> [u8; 2] {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret).unwrap();
    mac.update(ciphertext);
    mac.finalize().into_bytes()[..2].try_into().unwrap()
}

fn hash(message: &[u8], receiver: &[u8; 32]) -> [u8; 4] {
    let digest = Sha256::digest([message, receiver].concat());
    digest[..4].try_into().unwrap()
}

impl Member {
    pub fn new(number: u8, room: [u8; 32]) -> Self {
        let id = Identity::from_private_key(PrivateKey::Seed([number; 32]));
        Self {
            secret: id.shared_secret_with_ed25519_public(&room).unwrap(),
            id,
            room,
            route: None,
            clock: 1_000,
            confirms: true,
            got: Vec::new(),
            acks: Vec::new(),
            responses: Vec::new(),
            cli: Vec::new(),
        }
    }

    pub fn author(&self) -> [u8; 4] {
        self.key()[..4].try_into().unwrap()
    }

    pub fn key(&self) -> &[u8; 32] {
        self.id.public_key()
    }

    pub fn texts(&self) -> Vec<&str> {
        self.got.iter().map(|post| post.text.as_str()).collect()
    }

    fn encrypt(&self, plaintext: &[u8]) -> ([u8; 2], Vec<u8>) {
        let mut bytes = plaintext.to_vec();
        bytes.resize(bytes.len().next_multiple_of(16), 0);
        let cipher = Aes128::new_from_slice(&self.secret[..16]).unwrap();
        for block in bytes.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.into());
        }
        (mac(&self.secret, &bytes), bytes)
    }

    fn decrypt(&self, payload: &DirectEncryptedPayload) -> Option<Vec<u8>> {
        if payload.destination_hash != self.key()[0]
            || payload.source_hash != self.room[0]
            || payload.mac != mac(&self.secret, &payload.ciphertext)
        {
            return None;
        }
        let mut bytes = payload.ciphertext.clone();
        let cipher = Aes128::new_from_slice(&self.secret[..16]).unwrap();
        for block in bytes.as_chunks_mut::<16>().0 {
            cipher.decrypt_block(block.into());
        }
        Some(bytes)
    }

    fn packet(&self, payload: Payload) -> Vec<u8> {
        let route_type = match self.route {
            Some(_) => RouteType::Direct,
            None => RouteType::Flood,
        };
        Packet {
            route_type,
            transport_codes: None,
            path: RoutePath::Normal(self.route.clone().unwrap_or(Path::empty())),
            payload,
        }
        .encode()
        .unwrap()
    }

    fn sealed(&self, plaintext: &[u8]) -> DirectEncryptedPayload {
        let (mac, ciphertext) = self.encrypt(plaintext);
        DirectEncryptedPayload {
            destination_hash: self.room[0],
            source_hash: self.key()[0],
            mac,
            ciphertext,
        }
    }

    fn tick(&mut self) -> [u8; 4] {
        self.clock += 1;
        self.clock.to_le_bytes()
    }

    /// A login. Only one to a room has `since`, for the posts after that time.
    pub fn login(&mut self, password: &str, since: Option<u32>) -> Vec<u8> {
        let mut plaintext = self.tick().to_vec();
        plaintext.extend(since.into_iter().flat_map(u32::to_le_bytes));
        plaintext.extend(password.bytes());
        let (mac, ciphertext) = self.encrypt(&plaintext);
        self.packet(Payload::AnonymousRequest(AnonymousRequestPayload {
            destination_hash: self.room[0],
            sender_pubkey: *self.key(),
            mac,
            ciphertext,
        }))
    }

    /// A post, and what the room should confirm it with.
    pub fn post(&mut self, text: &str) -> (Vec<u8>, Vec<u8>) {
        self.tick();
        self.post_again(text, 0)
    }

    /// The last post once more, as the app sends one that wasn't confirmed.
    pub fn post_again(&self, text: &str, attempt: u8) -> (Vec<u8>, Vec<u8>) {
        self.text(PLAIN << 2 | attempt, text)
    }

    pub fn command(&mut self, text: &str) -> Vec<u8> {
        self.tick();
        self.text(CLI << 2, text).0
    }

    fn text(&self, flags: u8, text: &str) -> (Vec<u8>, Vec<u8>) {
        let mut plaintext = self.clock.to_le_bytes().to_vec();
        plaintext.push(flags);
        plaintext.extend(text.bytes());
        (
            self.packet(Payload::TextMessage(self.sealed(&plaintext))),
            hash(&plaintext, self.key()).to_vec(),
        )
    }

    /// A request, and what the room confirms it with if it is a keep-alive.
    pub fn request(&mut self, data: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut plaintext = self.tick().to_vec();
        plaintext.extend(data);
        let packet = self.packet(Payload::Request(self.sealed(&plaintext)));
        plaintext.resize(9, 0);
        (packet, hash(&plaintext, self.key()).to_vec())
    }

    /// Takes a packet it heard, and returns what it sends back.
    pub fn receive(&mut self, packet: &Packet) -> Option<Vec<u8>> {
        let RoutePath::Normal(path) = &packet.path else {
            return None;
        };
        if packet.route_type.is_direct() && path.hop_count() > 0 {
            return None;
        }
        match &packet.payload {
            Payload::Ack(ack) => {
                self.acks.push(ack.ack_hash.clone());
                None
            }
            Payload::Response(payload) => {
                let response = self.decrypt(payload)?;
                self.responses.push(response);
                None
            }
            Payload::Path(payload) => {
                let found = PathPlaintext::decode(&self.decrypt(payload)?).unwrap();
                self.route = Some(found.path);
                if found.extra_type == Some(PayloadKind::Response) {
                    self.responses.push(found.extra_payload);
                }
                self.confirms
                    .then(|| self.route_back(path, None, Vec::new()))
            }
            Payload::TextMessage(payload) => {
                let mut bytes = self.decrypt(payload)?;
                while bytes.last() == Some(&0) {
                    bytes.pop();
                }
                self.receive_text(&bytes, packet.route_type, path)
            }
            _ => None,
        }
    }

    fn receive_text(&mut self, bytes: &[u8], route: RouteType, path: &Path) -> Option<Vec<u8>> {
        if bytes[4] >> 2 == CLI {
            self.cli
                .push(String::from_utf8(bytes[5..].to_vec()).unwrap());
            return None;
        }
        assert_eq!(bytes[4] >> 2, SIGNED);
        self.got.push(Post {
            timestamp: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            author: bytes[5..9].try_into().unwrap(),
            text: String::from_utf8(bytes[9..].to_vec()).unwrap(),
        });
        if !self.confirms {
            return None;
        }
        let ack_hash = hash(bytes, self.key()).to_vec();
        Some(if route.is_flood() {
            self.route_back(path, Some(PayloadKind::Ack), ack_hash)
        } else {
            self.packet(Payload::Ack(AckPayload { ack_hash }))
        })
    }

    /// Tells the room which route its flood took.
    fn route_back(&self, path: &Path, extra_type: Option<PayloadKind>, extra: Vec<u8>) -> Vec<u8> {
        let plaintext = PathPlaintext {
            path: path.clone(),
            extra_type,
            extra_payload: extra,
        };
        self.packet(Payload::Path(self.sealed(&plaintext.encode().unwrap())))
    }
}

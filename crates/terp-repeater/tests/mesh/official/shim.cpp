// Lets the simulated mesh drive the official repeater, one node at a time. It is
// compiled once more for the official room server, with OFFICIAL_ROOM.
#include <RNG.h> // before MyMesh.h, which has a macro with a name it uses

#include "MyMesh.h"
#include <ed_25519.h>

#ifdef OFFICIAL_ROOM
#define official_new official_room_new
#define official_delete official_room_delete
#define official_command official_room_command
#define official_receive official_room_receive
#define official_sent official_room_sent
#define official_loop official_room_loop

extern thread_local uint32_t now_ms;
#else
SimBoard board;
SimRadioDriver radio_driver;
SimSensors sensors;
thread_local uint16_t battery_mv = 4000;
thread_local float temperature = NAN;
SimRtc rtc_clock;

// Only for creating keys, which the simulator does itself.
RNGClass RNG;
RNGClass::RNGClass() {}
RNGClass::~RNGClass() {}
void RNGClass::rand(uint8_t *, size_t) { abort(); }

// One per thread, as tests run side by side.
thread_local uint32_t now_ms;
uint32_t millis() { return now_ms; }
#endif

namespace {

struct SimRadio : mesh::Radio {
  bool receiving = false;
  bool sending = false, sent = false;
  uint8_t in[MAX_TRANS_UNIT], out[MAX_TRANS_UNIT];
  int in_len = 0, out_len = 0;

  int recvRaw(uint8_t *bytes, int) override {
    int len = in_len;
    memcpy(bytes, in, len);
    in_len = 0;
    return len;
  }

  // The formula RadioLib uses for SF7 to SF10 at 62.5 kHz with a CRC, and the 32 symbol
  // preamble that the official firmware sets for SF8 and below.
  uint32_t getEstAirtimeFor(int len) override {
    const int sf = LORA_SF;
    int blocks = (8 * len - 4 * sf + 28 + 16 + 4 * sf - 1) / (4 * sf);
    return (uint32_t)((32 + 4.25 + 8 + blocks * LORA_CR) * (1 << sf) / 62.5);
  }

  float packetScore(float, int) override { return 1; }

  bool startSendRaw(const uint8_t *bytes, int len) override {
    memcpy(out, bytes, len);
    out_len = len;
    sending = true;
    return true;
  }

  bool isSendComplete() override { return sent; }
  void onSendFinished() override { sending = sent = false; }
  bool isInRecvMode() const override { return !sending; }
  bool isReceiving() override { return receiving; }
  float getLastRSSI() const override { return -90; }
  float getLastSNR() const override { return 5; }
};

struct SimClock : mesh::MillisecondClock {
  unsigned long getMillis() override { return now_ms; }
};

struct SimRng : mesh::RNG {
  uint32_t state;
  void random(uint8_t *bytes, size_t len) override {
    while (len--) {
      state ^= state << 13;
      state ^= state >> 17;
      state ^= state << 5;
      *bytes++ = state >> 24;
    }
  }
};

struct Node {
  SimRadio radio;
  SimClock clock;
  SimRtc rtc;
  SimRng rng;
  SimpleMeshTables tables;
  MyMesh mesh{board, radio, clock, rng, rtc, tables};
};

} // namespace

extern "C" {

Node *official_new(const uint8_t *seed, uint32_t random) {
  fs::disk.clear();
  now_ms = 0; // its constructor reads the clock, which still has the last run's time
  // The parentheses zero its memory, as for the global it is on a board. It
  // doesn't set all of its settings itself.
  Node *node = new Node();
  node->rng.state = random;
  uint8_t keys[PRV_KEY_SIZE + PUB_KEY_SIZE];
  ed25519_create_keypair(keys + PRV_KEY_SIZE, keys, seed);
  node->mesh.self_id.readFrom(keys, sizeof(keys));

  // Nodes that start together would also advertise together every 2 minutes.
  node->mesh.getNodePrefs()->advert_interval = 120;
  node->mesh.begin(&LittleFS);
  node->mesh.sendSelfAdvertisement(16000, false);
  return node;
}

void official_delete(Node *node) { delete node; }

void official_command(Node *node, const char *line) {
  char command[160], reply[160];
  snprintf(command, sizeof(command), "%s", line);
  node->mesh.handleCommand(0, command, reply);
}

#ifndef OFFICIAL_ROOM
void official_measure(uint16_t mv, float celsius) {
  battery_mv = mv;
  temperature = celsius;
}

// Starts with settings from an old version, which it then stores the new way.
void official_start_with_old_prefs(const uint8_t *bytes, size_t len) {
  fs::disk.clear();
  fs::disk["/com_prefs"].assign((const char *)bytes, len);
  Node *node = new Node();
  node->mesh.begin(&LittleFS);
  delete node;
}

void official_save_identity(Node *node) {
  IdentityStore(LittleFS, "/identity").save("_main", node->mesh.self_id);
}

// Copies a file it has written. Returns its length, 0 if there is none.
size_t official_file(const char *path, uint8_t *bytes, size_t size) {
  File file = LittleFS.open(path);
  return file ? file.readBytes(bytes, size) : 0;
}
#endif

void official_receive(Node *node, const uint8_t *bytes, size_t len) {
  memcpy(node->radio.in, bytes, len);
  node->radio.in_len = len;
}

void official_sent(Node *node) { node->radio.sent = true; }

// Runs the main loop once. Returns the length of a packet it starts sending,
// and whether it has more to send.
size_t official_loop(Node *node, uint32_t now, bool receiving, uint8_t *packet,
                     uint32_t *airtime_ms, bool *pending) {
  now_ms = now;
  node->radio.receiving = receiving;
  node->mesh.loop();
  size_t len = node->radio.out_len;
  node->radio.out_len = 0;
  memcpy(packet, node->radio.out, len);
  *airtime_ms = node->radio.getEstAirtimeFor(len);
#ifdef OFFICIAL_ROOM
  *pending = true; // it doesn't say
#else
  *pending = node->mesh.hasPendingWork();
#endif
  return len;
}
}

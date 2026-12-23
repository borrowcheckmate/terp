// Stands in for the Arduino core, board and libraries that the official
// repeater includes, so that its code builds unchanged on a computer.
// Files are kept in memory, until the thread makes a new node.
#pragma once
#include <math.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <map>
#include <string>

template <typename A, typename B> auto min(A a, B b) { return a < b ? a : b; }
template <typename A, typename B> auto max(A a, B b) { return a > b ? a : b; }

#define DEC 10
#define HEX 16
#define constrain(value, low, high) ((value) < (low) ? (low) : (value) > (high) ? (high) : (value))

uint32_t millis();
inline void delay(uint32_t) {}
// Each node has its own random numbers, so these stay unused.
inline void randomSeed(unsigned long) {}
inline long random(long low, long) { return low; }
inline char *ltoa(long value, char *text, int) { sprintf(text, "%ld", value); return text; }
inline char *itoa(int value, char *text, int) { sprintf(text, "%d", value); return text; }

class Print {
public:
  virtual ~Print() = default;
  virtual size_t write(uint8_t) { return 1; }
  virtual size_t write(const uint8_t *, size_t size) { return size; }
  virtual void flush() {}
  size_t print(const char *text) { return write((const uint8_t *)text, strlen(text)); }
  size_t print(char c) { return write((const uint8_t *)&c, 1); }
  size_t print(int value, int = DEC) { return print(std::to_string(value).c_str()); }
  size_t print(unsigned value, int = DEC) { return print(std::to_string(value).c_str()); }
  size_t print(long value, int = DEC) { return print(std::to_string(value).c_str()); }
  size_t print(unsigned long value, int = DEC) { return print(std::to_string(value).c_str()); }
  size_t print(double value, int decimals = 2) {
    char text[64];
    snprintf(text, sizeof(text), "%.*f", decimals, value);
    return print(text);
  }
  template <typename T> size_t println(T, int = DEC) { return 0; }
  size_t println() { return 0; }
  size_t printf(const char *, ...) { return 0; }
};

class Stream : public Print {
public:
  virtual int available() { return 0; }
  virtual int read() { return -1; }
  virtual int peek() { return -1; }
  size_t readBytes(uint8_t *bytes, size_t size) {
    size_t done = 0;
    for (int c; done < size && (c = read()) >= 0; done++) bytes[done] = c;
    return done;
  }
};
inline Stream Serial;

namespace fs {
inline thread_local std::map<std::string, std::string> disk;
class File : public Stream {
  std::string *data = nullptr;
  size_t at = 0;

public:
  File(std::string *data = nullptr) : data(data) {}
  size_t write(uint8_t c) override { return write(&c, 1); }
  size_t write(const uint8_t *bytes, size_t size) override {
    data->append((const char *)bytes, size);
    return size;
  }
  int available() override { return data->size() - at; }
  int read() override { return at < data->size() ? (uint8_t)(*data)[at++] : -1; }
  int read(uint8_t *bytes, size_t size) { return readBytes(bytes, size); }
  void close() {}
  operator bool() const { return data; }
};
class FS {
public:
  bool exists(const char *path) { return disk.count(path); }
  bool remove(const char *path) { return disk.erase(path); }
  bool mkdir(const char *) { return false; }
  bool format() { return false; }
  File open(const char *path, const char *mode = "r", bool = false) {
    if (*mode == 'w') disk[path].clear();
    return disk.count(path) ? File(&disk[path]) : File();
  }
};
} // namespace fs
using fs::File;
inline fs::FS LittleFS;

class DateTime {
public:
  DateTime(uint32_t) {}
  int hour() const { return 0; }
  int minute() const { return 0; }
  int second() const { return 0; }
  int day() const { return 0; }
  int month() const { return 0; }
  int year() const { return 0; }
};

// Encodes as the library does.
class CayenneLPP {
  std::string bytes;
  void add(uint8_t channel, uint8_t type, int value) {
    for (int byte : {(int)channel, (int)type, value >> 8, value}) bytes += (char)byte;
  }

public:
  explicit CayenneLPP(size_t) {}
  void reset() { bytes.clear(); }
  uint8_t *getBuffer() { return (uint8_t *)&bytes[0]; }
  uint8_t getSize() const { return bytes.size(); }
  void addVoltage(uint8_t channel, float volts) { add(channel, 116, lround(volts * 100)); }
  void addTemperature(uint8_t channel, float celsius) { add(channel, 103, lround(celsius * 10)); }
};

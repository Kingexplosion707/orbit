#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// The Rust core, ios/core/src/lib.rs.
typedef void (*orbit_sink)(const char *json);
bool orbit_start(const char *config, orbit_sink sink);
void orbit_stop(void);
void orbit_wake(void);
bool orbit_send(const char *json);
bool orbit_send_file(const char *path, const char *name);
bool orbit_send_frame(uint8_t stream, uint8_t turn, const uint8_t *jpg, size_t len);

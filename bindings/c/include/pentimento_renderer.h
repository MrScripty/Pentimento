#ifndef PENTIMENTO_RENDERER_V1_H
#define PENTIMENTO_RENDERER_V1_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Synchronous ABI. Use handles and borrowed data only on the creating
 * thread. A call for a session ends ALL previous borrows from that session.
 * No re-entry. Never resize or free library data. No trailing NUL bytes. */
#define PEN_OK 0u
#define PEN_INVALID 1u
#define PEN_EXPIRED 2u
#define PEN_LIMIT 3u
#define PEN_UNAVAILABLE 4u
#define PEN_PANIC 5u

typedef struct {
    uint32_t status;
    uint32_t size;
    uint8_t *data;
} PenInput;

typedef struct {
    uint32_t status;
    uint32_t size;
    const uint8_t *data;
} PenOutput;

/* Returns zero if unavailable. Close each nonzero session once. */
uint64_t pentimento_v1_open(void);
uint32_t pentimento_v1_close(uint64_t session);

/* Fill exactly size bytes with one v1 UTF-8 JSON envelope, then submit.
 * The reserve limit is 16 MiB. Status zero on submit means a JSON reply
 * is available. Check its result/error discriminator for command success.
 * A panic retires the session. Other errors permit a fresh reservation. */
PenInput pentimento_v1_reserve(uint64_t session, uint32_t size);
PenOutput pentimento_v1_submit(uint64_t session);

/* Borrow a chunked result without base64. Send release after consuming it. */
PenOutput pentimento_v1_output(uint64_t session, uint64_t handle);

#ifdef __cplusplus
}
#endif
#endif

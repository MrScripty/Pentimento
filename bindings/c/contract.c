#include "pentimento_renderer.h"
#include <assert.h>
#include <pthread.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

_Static_assert(offsetof(PenInput, data) == 8, "input layout");
_Static_assert(offsetof(PenOutput, data) == 8, "output layout");
_Static_assert(sizeof(PenInput) == 16 && sizeof(PenOutput) == 16, "Linux x86-64 ABI");

static char *request(uint64_t id, const char *json, const char *expected) {
    size_t length = strlen(json);
    assert(length <= UINT32_MAX);
    PenInput input = pentimento_v1_reserve(id, (uint32_t)length);
    assert(input.status == PEN_OK && input.size == length);
    memcpy(input.data, json, length);
    PenOutput reply = pentimento_v1_submit(id);
    assert(reply.status == PEN_OK && reply.size);
    char *text = malloc((size_t)reply.size + 1);
    assert(text);
    memcpy(text, reply.data, reply.size);
    text[reply.size] = 0;
    assert(strstr(text, expected));
    return text;
}

#define JOB(command) "{\"version\":1,\"request_id\":\"c\",\"command\":{" command "}}"

static void *other_thread(void *opaque) {
    uint64_t id = *(uint64_t *)opaque;
    assert(pentimento_v1_close(id) == PEN_EXPIRED);
    uint64_t other = pentimento_v1_open();
    assert(other && other != id);
    free(request(other, JOB("\"op\":\"render\""), "no_scene"));
    assert(pentimento_v1_close(other) == PEN_OK);
    return NULL;
}

int main(void) {
    uint64_t id = pentimento_v1_open();
    assert(id);
    assert(pentimento_v1_reserve(id, UINT32_MAX).status == PEN_LIMIT);
    assert(pentimento_v1_reserve(id, 0).status == PEN_INVALID);
    PenInput bad = pentimento_v1_reserve(id, 1);
    assert(bad.status == PEN_OK);
    bad.data[0] = 0xff;
    assert(pentimento_v1_submit(id).status == PEN_INVALID);
    assert(pentimento_v1_submit(id).status == PEN_INVALID);
    free(request(id, "{", "invalid_request"));
    free(request(id, "{\"version\":2,\"request_id\":\"a\",\"command\":{\"op\":\"describe\"}}",
                 "unsupported_version"));
    free(request(id, JOB("\"op\":\"describe\",\"extra\":true"), "invalid_request"));
    free(request(id, JOB("\"op\":\"load\",\"scene\":{},\"lights\":{\"environment\":[2,1,0.5]}"),
                 "\"loaded\":true"));
    pthread_t thread;
    assert(pthread_create(&thread, NULL, other_thread, &id) == 0);
    assert(pthread_join(thread, NULL) == 0);
    char *result = request(id, JOB("\"op\":\"render\",\"size\":[2,2],\"samples\":1,"
        "\"format\":\"rgba32f\",\"job\":{\"output_space\":\"rec709\"}"), "\"byte_length\":64");
    const char *field = strstr(result, "\"handle\":");
    assert(field);
    uint64_t handle = strtoull(field + strlen("\"handle\":"), NULL, 10);
    free(result);
    assert(handle);
    PenOutput output = pentimento_v1_output(id, handle);
    assert(output.status == PEN_OK && output.size == 64);
    float pixel[4];
    memcpy(pixel, output.data, sizeof(pixel));
    assert(pixel[0] == 2 && pixel[1] == 1 && pixel[2] == 0.5f && pixel[3] == 1);
    free(request(id, JOB("\"op\":\"clear\""), "\"loaded\":false"));
    assert(pentimento_v1_output(id, handle).status == PEN_EXPIRED);
    assert(pentimento_v1_close(id) == PEN_OK);
    assert(pentimento_v1_submit(id).status == PEN_EXPIRED);
    assert(pentimento_v1_close(id) == PEN_EXPIRED);
    puts("C ABI contract passed");
    return 0;
}

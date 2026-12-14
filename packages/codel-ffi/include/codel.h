#ifndef CODEL_H
#define CODEL_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Synchronous UTF-8 JSON. The callback must reply once before returning.
   Context belongs to the caller. Neither call nor sink may escape the callback. */
typedef void (*codel_provider)(uintptr_t context, const char *call, void *sink);
void codel_reply(void *sink, const char *response);
char *codel_invoke(const char *request, codel_provider provider, uintptr_t context);
void codel_free(char *response);
#ifdef __cplusplus
}
#endif
#endif

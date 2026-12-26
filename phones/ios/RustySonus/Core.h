#pragma once

void rustysonus_open(const char *folder);
void rustysonus_ask(const char *json);
/// Give the result back to rustysonus_free.
char *rustysonus_view(void);
void rustysonus_free(char *text);

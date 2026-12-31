/* Query Bash's linked editor through a temporary loadable builtin. */
#include <stdio.h>

extern const char *rl_library_version;
extern int rl_readline_version;

static int probe(void *args) {
    (void)args;
    printf("rl_library_version=%s rl_readline_version=0x%04x\n",
           rl_library_version, rl_readline_version);
    return 0;
}

static const char *help[] = {NULL};
struct builtin {
    const char *name;
    int (*fn)(void *);
    int flags;
    const char **help;
    const char *usage;
    void *handle;
} rlprobe_struct = {"rlprobe", probe, 1, help, "rlprobe", NULL};

"""Each case is a fresh shell. File contents are plain shell scripts."""

from dataclasses import dataclass

OBSERVE = r"""printf 'init <%s>\n' "${PS1-unset}"
"""
BODY = r"""printf 'body <%s>\n' "${PS1-unset}"
"""
OLD = "echo inherited\n"
REPLACEMENT = "echo replacement\n"
STATE = r"""printf 'body <%s>\n' "${BASH_ENV+set}"
"""


@dataclass(frozen=True)
class Case:
    name: str
    mode: str = "command"
    profile: str = ""
    profile_name: str = ".bash_profile"
    init: str | None = OLD
    body: str = STATE
    niu_env: bool = False
    ps1: str | None = None
    ps2: str | None = None
    indirect: bool = False


CASES = [
    Case("I1", profile="unset BASH_ENV"),
    Case("I2", "file", "unset -v BASH_ENV", ".bash_login"),
    Case("I3", "stdin", "drop() { unset BASH_ENV; }\ndrop", ".profile"),
    Case("I4", profile='BASH_ENV="$HOME/new"\nunset BASH_ENV',
         init="echo stale >&2\nexit 19\n"),
    # NIU_ENV is a host extension. After it is unset, BASH_ENV should win.
    Case("I5", profile="unset NIU_ENV", niu_env=True),
    Case("I6", profile="unset NIU_ENV BASH_ENV", niu_env=True),
    Case("I7", profile="unset C47_FILE", indirect=True),
    Case("I8", profile="BASH_ENV='${HOME}/.c47-init'\nunset HOME",
         body='echo "home <${HOME+set}>"\n'),
    Case("I9", profile="BASH_ENV='${HOME}/.c47-init'\nHOME=",
         body='echo "home <${HOME+set}>"\n'),
    Case("I-empty", profile="BASH_ENV="),
    Case("I-replace", profile='BASH_ENV="$HOME/new"'),
    Case("I-keep", profile=":"),
    Case("I-expand", profile=":", indirect=True),
    Case("J1", ps1="from-env", init=OBSERVE, body=BODY),
    Case("J2", "file", ps1="", init=OBSERVE, body=BODY),
    Case("J3", "stdin", ps1="from-env", init=OBSERVE + "PS1=local\n", body=BODY),
    # Use empty PS1 here so /etc/profile doesn't load a distro interactive rc.
    Case("J4", ps1="", profile=OBSERVE.replace("init", "profile") + "PS1=login",
         init=OBSERVE, body=BODY),
    Case("J5", ps1="from-env", init="/usr/bin/printenv PS1\necho child=$?\n",
         body=BODY),
    Case("J6", ps1="from-env", init="if [[ -v PS1 ]]; then echo prompt >&2; exit 23; fi\n",
         body=BODY),
    Case("J7", ps1="one", ps2="two", init='echo "${PS1-unset}/${PS2-unset}"\n',
         body=BODY),
    Case("J8", ps1="from-env", init="PS1=local\n/usr/bin/printenv PS1\necho child=$?\n",
         body=BODY),
    # Original issue #117 assertions, with no startup file.
    Case("J9", ps1=r"\u@\h:\w\$ ", init=None, body='echo "[$PS1]"'),
    Case("J10", ps1="`__git_ps1` $ ", init=None,
         body="""test "$PS1" = '`__git_ps1` $ ' && echo visible"""),
    Case("J-absent", init=OBSERVE, body=BODY),
    Case("J-export", ps1="from-env", init="export PS1=chosen\n",
         body=BODY + "/usr/bin/printenv PS1\n"),
]

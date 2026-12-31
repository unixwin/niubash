"""Fresh invocation probes. A C before the number marks a control in each group."""

QUERY = 'shopt -p expand_aliases'
ALIASES = 'expand_aliases'
CALL = "alias say='printf ok'\nsay\n"
BIND = 'printf "<%s>\\n" "$0" "$#" "$@"'

# Files in each otherwise empty working directory, beside the empty/ directory.
FILES = {
    'aliases': "alias say='printf imported'\n",
    'alias.sh': CALL,
    'ok.sh': 'printf file\n',
}


def probe(name, *args, argv0='bash', stdin='', **env):
    return dict(id=name, argv=[argv0, *args], env=env, stdin=stdin)


CASES = [
    probe('K1', '-c', QUERY, BASHOPTS=ALIASES),
    probe('K2', '-c', QUERY + ' nullglob', BASHOPTS='nullglob:expand_aliases'),
    probe('K3', '-c', CALL, BASHOPTS=ALIASES),
    probe('K4', '-s', stdin=CALL, BASHOPTS=ALIASES),
    probe('K5', 'alias.sh', BASHOPTS=ALIASES),
    probe('K6', '-c', 'say', BASHOPTS=ALIASES, BASH_ENV='./aliases'),
    probe('K7', '+O', ALIASES, '-c', QUERY, BASHOPTS=ALIASES),
    probe('K8', '-c', QUERY, SHELLOPTS='posix'),
    probe('K9', '-c', QUERY, POSIXLY_CORRECT='1'),
    probe('K10', '-c', QUERY, argv0='sh'),
    probe('K11', '+O', ALIASES, '-c', QUERY, POSIXLY_CORRECT='1'),
    probe('K12', '+O', ALIASES, '-c', QUERY, SHELLOPTS='posix'),
    probe('K13', '+O', ALIASES, '-c', QUERY, argv0='sh'),
    probe('K14', '--posix', '+O', ALIASES, '-c', QUERY),
    probe('K15', '-O', ALIASES, '+O', ALIASES, '-c', QUERY, BASHOPTS=ALIASES),
    probe('K16', '--posix', '-O', ALIASES, '+O', ALIASES, '-c', QUERY),
    probe('KC1', '-c', QUERY),
    probe('KC2', '-O', ALIASES, '-c', CALL, BASHOPTS=ALIASES),
    probe('KC3', '-p', '-c', QUERY, BASHOPTS=ALIASES),
    probe('KC4', '-c', QUERY, BASHOPTS='expand_aliases_extra'),
    probe('KC5', '-c', 'shopt -u expand_aliases; ' + QUERY, BASHOPTS=ALIASES),
    probe('KC6', '-r', '-c', QUERY, BASHOPTS=ALIASES),
    probe('KC7', '-c', QUERY, argv0='rbash', BASHOPTS=ALIASES),
    probe('KC8', '-p', '-O', ALIASES, '-c', QUERY, BASHOPTS=ALIASES),
    probe('KC9', '--posix', '+O', ALIASES, '-c', QUERY, BASHOPTS=ALIASES),
    probe('KC10', '--posix', '+O', ALIASES, '-O', ALIASES, '-c', QUERY),
    probe('KC11', '-o', 'posix', '+O', ALIASES, '-c', QUERY),

    # Use niu as both shells' name to isolate the case of the literal.
    probe('L1', '-c', ':', argv0='niu', BASH_ENV='.'),
    probe('L2', '-c', ':', argv0='niu', BASH_ENV='./empty'),
    probe('L3', '-s', argv0='niu', stdin='printf stdin\n', BASH_ENV='.'),
    probe('L4', '-s', argv0='niu', stdin='printf stdin\n', BASH_ENV='./empty'),
    probe('L5', '-c', 'printf cmd', 'named', BASH_ENV='.'),
    probe('L6', 'ok.sh', BASH_ENV='./empty'),
    probe('L7', '-c', 'exit 7', BASH_ENV='./empty/'),
    probe('L8', '-e', 'ok.sh', BASH_ENV='.'),
    probe('L9', '-s', stdin=':\n', BASH_ENV='./empty'),
    probe('LC1', './empty'),
    probe('LC2', '-c', ':', BASH_ENV='./missing'),
    probe('LC3', '-c', 'source ./empty; :'),

    probe('M1', '-c', '--', ':'),
    probe('M2', '-c', '-', ':'),
    probe('M3', '-c', '+', ':'),
    probe('M4', '-ec', '--', BIND, 'name', '-', '--', '+'),
    probe('M5', '-c', '-x', '-', ':'),
    probe('M6', '-c', '-o', 'pipefail', '+', BIND, 'name', 'a b'),
    probe('M7', '-c', '--', '--', ':'),
    probe('M8', '-c', '--'),
    probe('M9', '-c', '-'),
    probe('M10', '-c', '+'),
    probe('M11', '-c', '+', '-ex', ':'),
    probe('M12', '-c', '+', '+', '--', ':'),
    probe('M13', '-c', '-', '-x', ':'),
    probe('M14', '-c', '--', '-ex', ':'),
    probe('M15', '-c', '--', argv0='niu'),
    probe('MC1', '-c', BIND, '--', '-', '+'),
    probe('MC2', '-c', '-x', ':'),
    probe('MC3', '-c', ''),
    probe('MC4', '-c'),

    probe('N1', '-o', 'bad', '-c', ':'),
    probe('N2', '+o', 'bad', '-c', ':'),
    probe('N3', '-o', 'nullglob', '-c', 'printf unreachable', 'named'),
    probe('N4', '-c', '-o', 'bad-option', ':'),
    probe('N5', '-c', '+o', 'bad-option', ':'),
    probe('N6', '-o', 'bad', argv0='niu'),
    probe('N7', '-O', 'bad', argv0='niu'),
    probe('N8', '-c', '-o', 'restricted', ':'),
    probe('N9', '-c', '-O', 'bad', '-o', 'oops', ':'),
    probe('N10', '-o', 'bad: name', '-c', ':', argv0='/opt/niu'),
    probe('NC1', '-O', 'bad', '-c', ':'),
    probe('NC2', '+O', 'bad', '-c', ':'),
    probe('NC3', '-c', '-O', 'pipefail', ':'),
    probe('NC4', '-o', 'pipefail', '-O', 'nullglob', '-c', ':'),
    probe('NC5', '-o', 'pipefail', '-O', 'pipefail', '-c', ':'),
]

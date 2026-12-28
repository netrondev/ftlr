"""Used by names.sh. Compares the types of locals and the methods of calls, by place and name."""
import collections, os, re, sys

LIB = re.compile(r'(core|alloc|std|std_detect|proc_macro|unwind|panic_\w+)/src/')

def norm(p, cwd):
    if m := re.search(r'/registry/src/[^/]*/(.*)', p):
        return m[1]
    if m := re.search(r'(?:^|/)library/(.*)', p):
        return 'library/' + os.path.normpath(m[1])
    if LIB.match(p):
        return 'library/' + os.path.normpath(p)
    p = os.path.normpath(p if p.startswith('/') or p == '?' else cwd + '/' + p)
    m = re.search(r'/library/(.*)', p)
    return 'library/' + m[1] if m else p

def load(file, cwd):
    out = collections.defaultdict(set)
    for line in open(file):
        parts = line.rstrip('\n').split('\t')
        if len(parts) < 3:
            continue
        path, at = parts[0].rsplit(':', 1)
        what = parts[2]
        if what.startswith('def '):
            _, name, f = what.split(' ', 2)
            what = 'def ' + name.replace('r#', '') + ' ' + norm(f, cwd)
        out[norm(path, cwd), int(at), parts[1].replace('r#', ''), what[:3]].add(what)
    return out

# Constants that are not evaluated, and the types of `async` functions, are only roughly known.
def rough(s):
    s = re.sub(r'; [^;\]]*\]', '; _]', s)
    return s.replace('opaque', 'async')

records, work = sys.argv[1:3], sys.argv[3]
count = collections.Counter()
wrong = open(work + '/wrong', 'w')
for d in records:
    for args in sorted(f for f in os.listdir(d) if f.endswith('.args')):
        name = args[:-5]
        ours, theirs = work + '/ftl/' + name, work + '/rustc/' + name
        if not (os.path.exists(ours) and os.path.exists(theirs)):
            continue
        cwd = open(d + '/' + args, errors='replace').read().split('\0')[0]
        a, b = load(ours, cwd), load(theirs, cwd)
        for k, v in b.items():
            kind = k[3]
            if k not in a:
                count[kind, 'missing'] += 1
                print(name, 'missing', *k, sorted(v), sep='\t', file=wrong)
            elif a[k] <= v:
                count[kind, 'same'] += 1
            elif {rough(x) for x in a[k]} <= {rough(x) for x in v}:
                count[kind, 'same but for constants'] += 1
            else:
                bad = 'unknown' if any('ERROR' in x or 'VAR' in x for x in a[k]) else 'wrong'
                count[kind, bad] += 1
                print(name, bad, *k, sorted(a[k])[:3], sorted(v)[:3], sep='\t', file=wrong)
        for k in a.keys() - b.keys():
            count[k[3], 'only ours'] += 1
for kind, text in ('loc', 'types of locals'), ('def', 'methods'):
    c = {w: n for (k, w), n in count.items() if k == kind}
    all = sum(n for w, n in c.items() if w != 'only ours')
    good = c.get('same', 0) + c.get('same but for constants', 0)
    print(f'{text}: {good} of {all} agree, {100 * good / max(all, 1):.2f}%', dict(sorted(c.items())))

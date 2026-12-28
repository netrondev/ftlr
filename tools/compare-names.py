"""Used by names.sh. Places are compared by file, offset and name; things by kind, name and file."""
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
        what = parts[2].split(' ')
        if what[0] == 'def':
            what[1:3] = what[1].replace('r#', ''), norm(what[2], cwd)
        if what[0] == 'local':
            f, x = what[1].rsplit(':', 1)
            what[1] = norm(f, cwd) + ':' + x
        out[norm(path, cwd), int(at), parts[1].replace('r#', '')].add(' '.join(what))
    return out

records, work = sys.argv[1:3], sys.argv[3]
same = ours_only = theirs_only = crates = 0
wrong = []
for d in records:
    for args in sorted(f for f in os.listdir(d) if f.endswith('.args')):
        name = args[:-5]
        ours, theirs = work + '/ftl/' + name, work + '/rustc/' + name
        if not (os.path.exists(ours) and os.path.exists(theirs)):
            continue
        cwd = open(d + '/' + args, errors='replace').read().split('\0')[0]
        a, b = load(ours, cwd), load(theirs, cwd)
        crates += 1
        theirs_only += len(b.keys() - a.keys())
        for k, v in a.items():
            if k not in b:
                ours_only += 1
            elif v <= b[k]:
                same += 1
            else:
                wrong.append((name, k, sorted(v), sorted(b[k])))
print(f'{crates} crates: {same} places agree, {len(wrong)} differ; {ours_only} only ours, {theirs_only} only rustc\'s')
for w in wrong[:40]:
    print(*w)
sys.exit(bool(wrong))

# frozenset numeric aliasing, nested hash keys, cross-type equality, and set cycle stress
fs_bool = frozenset([True, False])
fs_int = frozenset([1, 0])
fs_float = frozenset([1.0, -0.0])

print("eq_all:", fs_bool == fs_int, fs_int == fs_float, fs_bool == fs_float)
print("cross_eq:", {True, 0.0} == fs_int, fs_float == {1, False})

# All aliases collapse to a single dict entry and single set element
d = {}
d[fs_bool] = "first"
d[fs_int] = "second"
d[fs_float] = "third"
print("dict_len:", len(d), d[fs_bool], d[frozenset([0, 1])])

# Nested tuples containing frozensets with numeric aliasing
k1 = (fs_bool, True, 0.0)
k2 = (fs_float, 1.0, False)
td = {k1: "nested_hit"}
print("tuple_fs:", td[k2], len(td))

# Repeated add / pop / clear / update cycles (deterministic checks only)
s = set()
for r in range(5):
    s.update(range(r * 10, r * 10 + 120))
    for _ in range(100):
        _ = s.pop()
    assert_ok = (len(s) == 20)
    if not assert_ok:
        raise RuntimeError("unexpected set len")
    s.clear()
print("cycles_ok:", len(s), bool(s))

# Large indexed dict with resizing, insertion order, and numeric hash aliasing
d = {}
for i in range(1000):
    d[i] = i * 3

# Update existing keys and verify insertion order is preserved
for i in range(0, 1000, 10):
    d[i] = d[i] + 1

total = 0
for i in range(1000):
    total += d[i]

print("len:", len(d), "total:", total)
print("first5:", list(d.keys())[:5], "last3:", list(d.keys())[-3:])

# Numeric aliasing across bool, int, float, and -0.0
alias = {True: "t", False: "f"}
alias[1.0] = "one_float"
alias[-0.0] = "neg_zero"
print("alias_len:", len(alias), alias[1], alias[True], alias[0], alias[False], alias[0.0])

# Tuple keys with numeric aliasing
td = {(1, 0): "pair"}
print("tuple_alias:", td[(True, 0.0)], td[(1.0, -0.0)])

# Verify collision/resize integrity with string keys
sd = {}
for i in range(250):
    sd[f"k_{i}"] = i
print("str_dict:", len(sd), sd["k_0"], sd["k_125"], sd["k_249"])

# Comparisons, chained comparisons, membership, identity, short-circuit logic
x = 5
print(1 < x < 10, 1 < x < 4, 1 <= 5 <= 5, 10 > x >= 5 > 0)
print(1 == 1.0, 1 == True, 0 == False, None is None, None is not False)
print("a" != "b", [1, 2] == [1, 2], [1, 2] < [1, 3], (1, 2) == (1, 2))
print(2 in [1, 2, 3], 4 not in [1, 2, 3])
print("el" in "hello", "zz" not in "hello")
print("k" in {"k": 1}, 1 in {"k": 1})
print(3 in range(0, 10, 3), 4 in range(0, 10, 3))

# Short-circuit operand return semantics
print(0 and 1 / 0)
print(1 and "yes")
print("" or "fallback")
print("first" or 1 / 0)
print(not 0, not 1, not [], not [0], not "", not "x", not None)
print("yes" if x > 3 else "no", "yes" if x > 10 else "no")

# Chained comparison evaluates middle expression once
calls = [0]
def probe(v):
    calls[0] += 1
    return v
print(1 < probe(5) < 10, calls[0])
print(10 < probe(5) < 20, calls[0])

# Miscellaneous edge cases: comments, blank lines, implicit line joining, single-line suites
data = [
    1,
    2,
        3,
]

# Top-level comment inside indented flow
if len(data) == 3:

    # Indented comment
# Unindented comment
    if data[0] == 1: print("inline")

# Semicolon-separated simple statements
a = 1; b = 2; print(a + b)

# Chained assignment
x = y = z = 7
print(x, y, z)

# Negative indexing on range and str
r = range(0, 10, 2)
print(r[0], r[-1], len(r), 4 in r, 5 in r)

# Function returning closure over parameter updated in outer scope
def late(x):
    def get():
        return x
    x = x + 10
    return get

print(late(5)())

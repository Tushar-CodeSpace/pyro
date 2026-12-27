# Lists, tuples, dicts, slicing, unpacking, container methods
xs = [1, 2, 3]
xs.append(4)
xs.extend([5, 6])
last = xs.pop()
first = xs.pop(0)
xs[0] = 20
xs[1] += 10
print(xs, last, first, len(xs))
print(xs[1:4], xs[:2], xs[2:], xs[::2], xs[::-1], xs[-1], xs[-2:])
print([1, 2] + [3, 4], [0] * 3, 2 * [7])

t = (10, 20, 30, 40)
print(t, (42,), (), t[1:3], t[::-1], len(t), t + (50,))

# Unpacking and swap
a, b = 1, 2
a, b = b, a
p, (q, r) = [10, (20, 30)]
print(a, b, p, q, r)

# Insertion-ordered dict
d = {"b": 2, "a": 1, "c": 3}
d["a"] = 100
d["d"] = 4
print(d)
print(d.get("a"), d.get("missing"), d.get("missing", -1))
print(list(d.keys()))
print(list(d.values()))
print(list(d.items()))
print({"x": 1, "y": 2} == {"y": 2, "x": 1})

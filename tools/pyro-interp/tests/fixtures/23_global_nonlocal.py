# Explicit global and nonlocal scoping declarations
g = 10

def mutate_global(delta):
    global g, created
    g += delta
    created = g * 2

def read_global():
    return g, created

mutate_global(5)
print("global:", read_global())

# Global rebinding inside a nested function
def nested_global():
    def inner():
        global g
        g = 100
    inner()

nested_global()
print("after nested global:", g)

# Nonlocal single-level mutable counter factory
def make_counter(start=0):
    count = start
    def inc(step=1):
        nonlocal count
        count += step
        return count
    return inc

c1 = make_counter()
c2 = make_counter(10)
print("counters:", c1(), c1(), c1(5), c2(), c2(3))

# Multi-level nonlocal passing through an intermediate function
def outer():
    total = 0
    def middle():
        def inner(v):
            nonlocal total
            total += v
            return total
        return inner
    add = middle()
    add(4)
    add(6)
    return total

print("multilevel nonlocal:", outer())

# Nonlocal does not leak to module globals
x = 999
def shadow():
    x = 1
    def bump():
        nonlocal x
        x += 9
    bump()
    return x

print("shadow:", shadow(), x)

# Closures created inside loops: late binding vs default-arg capture
def make_late():
    fns = []
    for i in range(4):
        fns.append(lambda: i)
    out = []
    for f in fns:
        out.append(f())
    return out

def make_early():
    fns = []
    for i in range(4):
        fns.append(lambda x=i: x)
    out = []
    for f in fns:
        out.append(f())
    return out

print("late:", make_late())
print("early:", make_early())

# Module-level loop closure
m_late = []
m_early = []
for k in range(3):
    m_late.append(lambda: k)
    m_early.append(lambda v=k: v)

print("mod_late:", m_late[0](), m_late[1](), m_late[2]())
print("mod_early:", m_early[0](), m_early[1](), m_early[2]())

# Nested closure capturing loop variable and inner default
def make_nested():
    fns = []
    for i in range(3):
        def factory(captured=i):
            return lambda y: captured * 10 + y
        fns.append(factory())
    return [fns[0](1), fns[1](2), fns[2](3)]

print("nested:", make_nested())

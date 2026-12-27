# Single inheritance, zero-arg super(), 2-arg super(Cls, self), overrides, and dunders
class Base:
    def __init__(self, name):
        self.name = name

    def describe(self):
        return f"Base({self.name})"

class Mid(Base):
    def __init__(self, name, mid_val):
        super().__init__(name)
        self.mid_val = mid_val

    def describe(self):
        return f"{super().describe()}->Mid({self.mid_val})"

class Leaf(Mid):
    def __init__(self, name, mid_val, items):
        super().__init__(name, mid_val)
        self.items = items

    def describe(self):
        return f"{super(Leaf, self).describe()}->Leaf({len(self.items)})"

    def __str__(self):
        return self.describe()

    def __repr__(self):
        return f"LeafObj({self.name})"

    def __len__(self):
        return len(self.items)

    def __add__(self, other):
        return Leaf(self.name + "+" + other.name, self.mid_val + other.mid_val, self.items + other.items)

l1 = Leaf("a", 1, [10, 20])
l2 = Leaf("b", 2, [30])
l3 = l1 + l2
print(l1)
print(repr(l1))
print(len(l1), len(l3))
print(l3.describe())
print(str(l3), repr(l3))

# Self-referential cycle safety for repr and equality
cyc_a = []
cyc_a.append(cyc_a)
print("cyc_a:", cyc_a, cyc_a == cyc_a)

cyc_d = {}
cyc_d["self"] = cyc_d
print("cyc_d:", cyc_d, cyc_d == cyc_d)

cyc_b = []
cyc_b.append(cyc_b)
try:
    _ = (cyc_a == cyc_b)
    print("ERROR: expected recursion error")
except RuntimeError:
    print("cycle eq caught")

try:
    _ = (cyc_a < cyc_b)
    print("ERROR: expected recursion error")
except RuntimeError:
    print("cycle cmp caught")

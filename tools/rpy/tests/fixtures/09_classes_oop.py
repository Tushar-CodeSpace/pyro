# Minimal OOP: class, __init__, attributes, methods, single inheritance, dunders
class Counter:
    step = 1

    def __init__(self, start=0):
        self.value = start

    def inc(self):
        self.value += self.step
        return self.value

c = Counter(10)
print(c.inc(), c.inc(), c.value, c.step)

class Animal:
    def __init__(self, name):
        self.name = name

    def speak(self):
        return f"{self.name} makes a noise"

class Dog(Animal):
    def __init__(self, name, tricks):
        Animal.__init__(self, name)
        self.tricks = tricks

    def speak(self):
        return f"{self.name} barks"

    def __str__(self):
        return f"Dog({self.name})"

    def __len__(self):
        return len(self.tricks)

class Puppy(Dog):
    def speak(self):
        return f"{self.name} yips"

a = Animal("Cat")
d = Dog("Rex", ["sit", "roll"])
p = Puppy("Pip", ["nap"])
print(a.speak())
print(d, d.speak(), len(d))
print(p, p.speak(), len(p))

class Vec2:
    def __init__(self, x, y):
        self.x = x
        self.y = y

    def __add__(self, other):
        return Vec2(self.x + other.x, self.y + other.y)

    def __repr__(self):
        return f"Vec2({self.x}, {self.y})"

v1 = Vec2(2, 3)
v2 = Vec2(5, -1)
v3 = v1 + v2
print(v3, str(v1), repr(v2))

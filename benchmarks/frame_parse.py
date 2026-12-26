class Frame:
    def __init__(self, width: int, height: int, title: str) -> None:
        self.width = width
        self.height = height
        self.title = title

    def area(self) -> int:
        return self.width * self.height


def main() -> None:
    total = 0
    for i in range(0, 50000):
        title = f"frame-{i % 100}"
        frame = Frame(80 + (i % 40), 24 + (i % 12), title)
        radius = i % 5
        total += frame.area() + radius + len(frame.title)
    print(total)


if __name__ == "__main__":
    main()

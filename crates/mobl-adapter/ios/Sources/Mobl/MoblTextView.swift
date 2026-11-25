import UIKit
import MoblC

final class MoblTextPosition: UITextPosition {
    let offset: Int
    init(_ offset: Int) { self.offset = offset }
}

final class MoblTextRange: UITextRange {
    let range: Range<Int>
    init(_ range: Range<Int>) { self.range = range }
    override var start: UITextPosition { MoblTextPosition(range.lowerBound) }
    override var end: UITextPosition { MoblTextPosition(range.upperBound) }
    override var isEmpty: Bool { range.isEmpty }
}

/// UITextInput over gpui's focused text field (UTF-16 offsets, view points). First responder only
/// while gpui has a focused text input, so the soft keyboard shows exactly then. Its frame is
/// MoblView's bounds, so its coordinates are gpui's. Hardware presses pass through it to MoblView
/// (its superview), which offers them to gpui first; unhandled ones reach UIKit's text system,
/// which types them here with `insertText`, so each key lands once.
final class MoblTextView: UIView, UITextInput {
    weak var inputDelegate: UITextInputDelegate?
    var markedTextStyle: [NSAttributedString.Key: Any]?
    lazy var tokenizer: UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)
    var autocorrectionType = UITextAutocorrectionType.default
    var autocapitalizationType = UITextAutocapitalizationType.none
    var spellCheckingType = UITextSpellCheckingType.default
    var returnKeyType = UIReturnKeyType.default

    override var canBecomeFirstResponder: Bool { true }

    /// Applies what gpui changed, outside gpui's draw (UIKit re-enters UITextInput synchronously).
    func sync() {
        var state = MoblTextState()
        mobl_text_sync(&state)
        if state.changes & MOBL_TEXT_CONFIGURATION != 0 {
            autocorrectionType = state.autocorrect ? .yes : .no
            spellCheckingType = state.suggestions ? .yes : .no
            autocapitalizationType = UITextAutocapitalizationType(rawValue: state.autocapitalization) ?? .none
            returnKeyType = UIReturnKeyType(rawValue: state.return_key) ?? .default
            if isFirstResponder { reloadInputViews() }
        }
        if state.changes & MOBL_TEXT_FOCUS != 0 {
            if state.focused {
                becomeFirstResponder()
            } else if isFirstResponder {
                superview?.becomeFirstResponder()  // MoblView keeps receiving hardware keys
            }
        }
        if state.changes & MOBL_TEXT_CHANGED != 0 {
            // gpui changed the text or selection itself; IME and autocorrect go stale otherwise.
            inputDelegate?.selectionWillChange(self)
            inputDelegate?.textWillChange(self)
            inputDelegate?.textDidChange(self)
            inputDelegate?.selectionDidChange(self)
        }
    }

    // UIKeyInput
    var hasText: Bool { mobl_text_length() > 0 }
    func insertText(_ text: String) { mobl_text_insert(text) }
    func deleteBackward() { mobl_text_delete_backward() }

    // UITextInput
    func text(in range: UITextRange) -> String? {
        guard let range = range as? MoblTextRange,
              let text = mobl_text_in_range(range.range.lowerBound, range.range.upperBound) else { return nil }
        defer { mobl_text_free(text) }
        return String(cString: text)
    }

    func replace(_ range: UITextRange, withText text: String) {
        guard let range = range as? MoblTextRange else { return }
        mobl_text_replace(range.range.lowerBound, range.range.upperBound, text)
    }

    var selectedTextRange: UITextRange? {
        get {
            var start = 0, end = 0
            return mobl_text_selected_range(&start, &end) ? MoblTextRange(start..<end) : nil
        }
        set {
            guard let range = newValue as? MoblTextRange else { return }
            mobl_text_select(range.range.lowerBound, range.range.upperBound)
        }
    }

    var markedTextRange: UITextRange? {
        var start = 0, end = 0
        return mobl_text_marked_range(&start, &end) ? MoblTextRange(start..<end) : nil
    }

    func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
        mobl_text_set_marked(markedText ?? "", selectedRange.location, selectedRange.location + selectedRange.length)
    }

    func unmarkText() { mobl_text_unmark() }

    var beginningOfDocument: UITextPosition { MoblTextPosition(0) }
    var endOfDocument: UITextPosition { MoblTextPosition(mobl_text_length()) }

    func textRange(from fromPosition: UITextPosition, to toPosition: UITextPosition) -> UITextRange? {
        guard let a = fromPosition as? MoblTextPosition, let b = toPosition as? MoblTextPosition else { return nil }
        return MoblTextRange(min(a.offset, b.offset)..<max(a.offset, b.offset))
    }

    func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
        guard let position = position as? MoblTextPosition else { return nil }
        let offset = position.offset + offset
        return (0...mobl_text_length()).contains(offset) ? MoblTextPosition(offset) : nil
    }

    func position(from position: UITextPosition, in direction: UITextLayoutDirection, offset: Int) -> UITextPosition? {
        switch direction {
        case .left: return self.position(from: position, offset: -offset)
        case .right: return self.position(from: position, offset: offset)
        default: return nil  // gpui handles vertical caret moves itself
        }
    }

    func compare(_ position: UITextPosition, to other: UITextPosition) -> ComparisonResult {
        let a = (position as? MoblTextPosition)?.offset ?? 0
        let b = (other as? MoblTextPosition)?.offset ?? 0
        return a < b ? .orderedAscending : a > b ? .orderedDescending : .orderedSame
    }

    func offset(from: UITextPosition, to toPosition: UITextPosition) -> Int {
        ((toPosition as? MoblTextPosition)?.offset ?? 0) - ((from as? MoblTextPosition)?.offset ?? 0)
    }

    func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? {
        direction == .left || direction == .up ? range.start : range.end
    }

    func characterRange(byExtending position: UITextPosition, in direction: UITextLayoutDirection) -> UITextRange? {
        guard let position = position as? MoblTextPosition else { return nil }
        let other = direction == .left || direction == .up
            ? max(0, position.offset - 1) : min(mobl_text_length(), position.offset + 1)
        return MoblTextRange(min(other, position.offset)..<max(other, position.offset))
    }

    func baseWritingDirection(for position: UITextPosition, in direction: UITextStorageDirection) -> NSWritingDirection { .natural }
    func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}

    func firstRect(for range: UITextRange) -> CGRect {
        guard let range = range as? MoblTextRange else { return .zero }
        return rect(range.range)
    }

    func caretRect(for position: UITextPosition) -> CGRect {
        guard let position = position as? MoblTextPosition else { return .zero }
        return rect(position.offset..<position.offset)
    }

    private func rect(_ range: Range<Int>) -> CGRect {
        var rect = CGRect.zero
        return mobl_text_rect(range.lowerBound, range.upperBound, &rect) ? rect : .zero
    }

    func selectionRects(for range: UITextRange) -> [UITextSelectionRect] { [] }
    func closestPosition(to point: CGPoint) -> UITextPosition? { nil }
    func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? { nil }
    func characterRange(at point: CGPoint) -> UITextRange? { nil }
}

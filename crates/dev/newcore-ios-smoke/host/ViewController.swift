// Swift shell for newcore-ios-smoke — mirrors the CLI-generated
// wrapper template (crates/tools/run/ios/templates/
// ViewController.swift) minus the splash screen. `ios_main` here is
// the smoke staticlib's own entry (backend_ios::newcore::run_in_view),
// same C ABI as the generated wrapper's.

import UIKit

class ViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .white
        let rawPtr = Unmanaged.passUnretained(view).toOpaque()
        ios_main(rawPtr)
    }

    private var keyboardShown = false
    private var keyboardReady = false
    private var lostFocus = false

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard ProcessInfo.processInfo.environment["NEWCORE_SMOKE_SELFTEST"] == "keyed-focus" else { return }
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(shown), name: UIResponder.keyboardDidShowNotification, object: nil)
        center.addObserver(self, selector: #selector(self.lost), name: UIResponder.keyboardWillHideNotification, object: nil)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
            let fields = self.editors(self.view)
            precondition(fields.map { $0.text ?? "" } == ["row1", "row2"])
            let field = fields[1]
            center.addObserver(self, selector: #selector(self.lost), name: UITextField.textDidEndEditingNotification, object: field)
            precondition(field.becomeFirstResponder() && field.isFirstResponder)
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
                self.report("before", field)
                precondition(self.editors(self.view) == fields && field.isFirstResponder)
                self.keyboardReady = self.keyboardShown && !self.lostFocus
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 5) {
                self.report("after", field)
                let moved = self.editors(self.view)
                let ok = moved.count == 2 && moved[0] === field && moved[1] === fields[0]
                    && field.isFirstResponder && self.keyboardReady && !self.lostFocus
                // Negative control after sampling the move. A real resignation
                // must trip the same observer even if the keyboard animates later.
                let detected = field.resignFirstResponder() && self.lostFocus
                print("[keyed-focus] move=\(ok) resignationDetected=\(detected)")
                fflush(stdout)
                exit(ok && detected ? 0 : 1)
            }
        }
    }

    private func editors(_ root: UIView) -> [UITextField] {
        if let field = root as? UITextField { return [field] }
        return root.subviews.flatMap { editors($0) }
    }

    @objc private func shown() { keyboardShown = true }
    @objc private func lost() { lostFocus = true }

    private func report(_ phase: String, _ field: UITextField) {
        let order = editors(view).compactMap { $0.text }
        print("[keyed-focus] \(phase) \(order) responder=\(field.isFirstResponder) keyboard=\(keyboardShown) interrupted=\(lostFocus)")
        fflush(stdout)
    }

    deinit {
        ios_teardown()
    }
}

import SwiftUI

struct EmulatorMenuContent: View {
    @Environment(EmulatorStore.self) private var emulatorStore
    let presentMainWindow: @MainActor () -> Void

    var body: some View {
        switch emulatorStore.status {
        case .loading:
            Text("Loading Android Emulators")
        case .ready:
            if emulatorStore.virtualDevices.isEmpty {
                Text("No Android Virtual Devices")
            } else {
                ForEach(emulatorStore.virtualDevices) { virtualDevice in
                    let leaseState = emulatorStore.leaseStates[virtualDevice.name]
                    Button {
                        AppLogger.emulator.info("Android Emulator selected from launcher menu")
                        // Only the main window can say why an emulator did not start.
                        emulatorStore.start(virtualDevice, onFailure: presentMainWindow)
                    } label: {
                        Text(verbatim: virtualDevice.name)
                        if let leaseState {
                            Text(verbatim: leaseState.label())
                        }
                    }
                }
            }

            Divider()

            Button("Refresh Emulator List") {
                emulatorStore.refreshVirtualDevices()
            }
        case .unavailable(let failure):
            Text(failure.title)

            Divider()

            Button("Retry") {
                emulatorStore.refreshVirtualDevices()
            }
        }
    }
}

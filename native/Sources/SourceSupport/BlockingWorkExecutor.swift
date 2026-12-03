import Foundation

public final class BlockingWorkExecutor: TaskExecutor, @unchecked Sendable {
    public static let queries = BlockingWorkExecutor(name: "AppleBridge.queries", threads: min(8, max(4, ProcessInfo.processInfo.activeProcessorCount)))
    public static let frames = BlockingWorkExecutor(name: "AppleBridge.frames", threads: 4)
    private let condition = NSCondition()
    private var jobs: [UnownedJob] = []
    private var next = 0

    private init(name: String, threads: Int) {
        for index in 0..<threads {
            let thread = Thread { [self] in work() }
            thread.name = name + "." + String(index)
            thread.qualityOfService = .userInitiated
            thread.start()
        }
    }

    public func enqueue(_ job: consuming ExecutorJob) {
        let job = UnownedJob(job)
        condition.lock()
        jobs.append(job)
        condition.signal()
        condition.unlock()
    }

    private func work() {
        let executor = asUnownedTaskExecutor()
        while true {
            condition.lock()
            while next == jobs.count { condition.wait() }
            let job = jobs[next]
            next += 1
            if next == jobs.count {
                jobs.removeAll(keepingCapacity: true)
                next = 0
            } else if next > 64 && next * 2 >= jobs.count {
                jobs.removeFirst(next)
                next = 0
            }
            condition.unlock()
            job.runSynchronously(on: executor)
        }
    }
}

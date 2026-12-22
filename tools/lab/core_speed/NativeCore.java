package com.requiem.app.core;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.List;

/** How long Core takes with the shared examples through JNI, with the names the app's NativeCore uses (#92). See run.sh. */
class NativeCore {
    static native long create(String config);
    static native long restore(String saved);
    static native String handle(long session, String input);
    static native String save(long session);
    static native void release(long session);

    /** One line for each thing: C a new example, S a step, R save the session and open it again. */
    static void round(List<String> lines) {
        long session = 0;
        for (String line : lines) {
            switch (line.charAt(0)) {
                case 'C' -> {
                    if (session != 0) release(session);
                    session = create(line.substring(2));
                }
                case 'S' -> handle(session, line.substring(2));
                default -> {
                    String saved = save(session);
                    release(session);
                    session = restore(saved);
                }
            }
        }
        release(session);
    }

    public static void main(String[] args) throws Exception {
        System.loadLibrary("requiem_ffi");
        List<String> lines = Files.readAllLines(Path.of(args[0]));
        int rounds = Integer.parseInt(args[1]);
        long examples = lines.stream().filter(line -> line.startsWith("C")).count();
        long steps = lines.size() - examples;
        for (int i = 0; i < rounds / 10; i++) round(lines);
        double[] times = new double[rounds];
        for (int i = 0; i < rounds; i++) {
            long start = System.nanoTime();
            round(lines);
            times[i] = (System.nanoTime() - start) / 1e3 / steps;
        }
        Arrays.sort(times);
        System.out.printf(java.util.Locale.ROOT, "%d examples, %d steps: %.1f us per step (median), %.1f (95 %%)%n",
            examples, steps, times[rounds / 2], times[rounds * 95 / 100]);
    }
}

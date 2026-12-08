package com.lagradost.cloudstream3;

/**
 * Desktop mock of CloudStream's Score value class. Providers build one with
 * Score.from10(...) when filling a search result.
 */
public final class Score {
    private final Double value;

    private Score(Double value) { this.value = value; }

    public static Score from10(Double v) { return new Score(v); }
    public static Score from10(double v) { return new Score(v); }
    public static Score from5(Double v)  { return new Score(v == null ? null : v * 2); }
    public static Score from100(Double v){ return new Score(v == null ? null : v / 10); }

    public Double getValue() { return value; }

    @Override
    public String toString() { return "Score(" + value + ")"; }
}

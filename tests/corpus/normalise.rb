# Shared normalisation for .mtxcfg comparison.
#
# Required by run.rb, differential.rb and gui_check.rb. It lives in its own file
# because the first two had already grown separate copies that differed in one
# meaningful way and several cosmetic ones, and a third consumer would have made
# that worse. The meaningful difference is now the `drop_keys:` argument.
#
# objectID and trackOrder hold raw pointer values cast to qulonglong
# (merge/mux_config.cpp:519-521), so they differ between runs of the same
# binary on the same input and must be tokenised before comparison.
#
# Done structurally rather than with regexes over the serialised text: the
# values move around as soon as the JSON is pretty-printed, and a normaliser
# that silently stops matching would let real differences through.
#
# The tokens must preserve *identity*, not merely hide the numbers. Replacing
# every id with the same placeholder would make trackOrder read as
# ["<id>", "<id>", ...], and a reordering -- which is exactly the kind of
# regression worth catching -- would compare equal. So each distinct pointer
# gets a stable token assigned in document order, and trackOrder is rewritten
# through the same table.
#
# The full set of pointer-valued fields, taken from the four
# reinterpret_cast<qulonglong> sites rather than discovered one at a time:
#
#   objectID       file  (source_file.cpp:175)  track (track.cpp:380)   integer
#   appendedTo     file  (source_file.cpp:180)  track (track.cpp:381)   integer, 0 = none
#   trackOrder     MuxConfig (mux_config.cpp:522)                       array of integers
#   appendedTracks track (track.cpp:378)                                array of *strings*
#
SCALAR_ID_KEYS = %w{objectID appendedTo}.freeze
LIST_ID_KEYS   = %w{trackOrder appendedTracks}.freeze

# Fields produced by Merge::Tab rather than by the item models. The differential
# harness drives the models, so it cannot produce these and drops them; the
# corpus keeps them, because for the corpus they are part of what is under test.
TAB_ONLY_KEYS = %w{destination destinationAuto destinationUniquenessSuffix}.freeze

def tokenise_ids(node, drop_keys: [])
  ids = {}

  # First pass: number the objects in the order they are defined, so tokens are
  # stable and identity-preserving.
  collect = nil
  collect = lambda do |n|
    case n
    when Hash  then n.each { |key, value| key == "objectID" ? (ids[value] ||= "<obj#{ids.size}>") : collect.call(value) }
    when Array then n.each { |value| collect.call(value) }
    end
  end
  collect.call(node)

  # A null pointer serialises as 0 and means "none"; it is not an identity.
  token = lambda { |value| value.to_i.zero? ? value : ids.fetch(value.to_i, "<unknown>") }

  rewrite = nil
  rewrite = lambda do |n|
    case n
    when Hash
      n.each_with_object({}) do |(key, value), out|
        next if drop_keys.include?(key)

        out[key] =
          if    SCALAR_ID_KEYS.include?(key) then token.call(value)
          elsif LIST_ID_KEYS.include?(key)   then Array(value).map { |v| token.call(v) }
          else                                    rewrite.call(value)
          end
      end
    when Array then n.map { |value| rewrite.call(value) }
    else n
    end
  end

  rewrite.call(node)
end

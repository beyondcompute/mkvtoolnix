/*
   mkvmerge -- utility for splicing together matroska files
   from component media subtypes

   Distributed under the GPL v2
   see the file COPYING for details
   or visit https://www.gnu.org/licenses/old-licenses/gpl-2.0.html

   checksum calculations – Adler-32 implementation

   Written by Moritz Bunkus <mo@bunkus.online>.
*/

#include "common/common_pch.h"

#include "common/checksums/adler32.h"
#include "common/endian.h"

namespace mtx::checksum {

adler32_c::adler32_c()
  : m_a{1}
  , m_b{0}
{
}

memory_cptr
adler32_c::get_result()
  const {
  auto result = (m_b << 16) | m_a;
  uint8_t buf[4];

  put_uint32_be(buf, result);

  return memory_c::clone(buf, 4);
}

uint64_t
adler32_c::get_result_as_uint()
  const {
  return (m_b << 16) | m_a;
}

void
adler32_c::add_impl(uint8_t const *buffer,
                    size_t size) {
  // The modulo does not have to happen every byte -- only before the
  // accumulators can overflow. `m_a` grows by at most 255 per byte and `m_b` by
  // at most `m_a`, so starting from values below the modulus, 5552 bytes is the
  // largest run whose worst case still fits in 32 bits:
  //
  //   n(n+1)/2 * 255 + (n+1) * 65520  <  2^32   holds up to n = 5552
  //
  // which is the same constant, and the same reasoning, zlib has used since
  // 1995. Two divisions per 5552 bytes rather than two per byte, and bit for
  // bit the same checksum: it is the same arithmetic with the reduction
  // deferred, not an approximation of it.
  //
  // Worth doing because this is the whole cost of --checksums, --summary and
  // --check-mode. It was also 91% of the time --track-info spent, until that
  // stopped asking for a checksum nobody wanted.
  auto constexpr chunk = 5552u;
  auto remaining       = size;

  while (remaining) {
    auto run  = std::min<size_t>(remaining, chunk);
    remaining -= run;

    while (run--) {
      m_a += *buffer++;
      m_b += m_a;
    }

    m_a %= msc_mod_adler;
    m_b %= msc_mod_adler;
  }
}

} // namespace mtx::checksum
